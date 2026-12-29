'use strict';

const path = require('node:path');
const fs = require('node:fs');
const { sameOrInside } = require('./shared');
const { t } = require('./i18n');

// Values from the version 1 API of VS Code's bundled Git extension.
const Status = Object.freeze({
  INDEX_MODIFIED: 0, INDEX_ADDED: 1, INDEX_DELETED: 2,
  INDEX_RENAMED: 3, INDEX_COPIED: 4, MODIFIED: 5, DELETED: 6,
  UNTRACKED: 7, IGNORED: 8, INTENT_TO_ADD: 9, INTENT_TO_RENAME: 10,
  TYPE_CHANGED: 11, ADDED_BY_US: 12, ADDED_BY_THEM: 13,
  DELETED_BY_US: 14, DELETED_BY_THEM: 15, BOTH_ADDED: 16,
  BOTH_DELETED: 17, BOTH_MODIFIED: 18
});

const RICH_STATUS = {
  index_modified: Status.INDEX_MODIFIED, index_added: Status.INDEX_ADDED, index_deleted: Status.INDEX_DELETED,
  index_renamed: Status.INDEX_RENAMED, index_copied: Status.INDEX_COPIED, index_type_changed: Status.TYPE_CHANGED,
  working_modified: Status.MODIFIED, working_deleted: Status.DELETED, working_renamed: Status.INTENT_TO_RENAME,
  intent_to_add: Status.INTENT_TO_ADD, type_changed: Status.TYPE_CHANGED, untracked: Status.UNTRACKED,
  untracked_directory: Status.UNTRACKED,
  conflicted: Status.BOTH_MODIFIED
};

function groups(state) {
  const working = state.workingTreeChanges || [];
  return [
    { id: 'merge', get label() { return t('change.group_conflicts'); }, changes: state.mergeChanges || [] },
    { id: 'index', get label() { return t('change.group_staged'); }, changes: state.indexChanges || [] },
    { id: 'working', get label() { return t('change.group_unstaged'); }, changes: working.filter(c => c.status !== Status.UNTRACKED) },
    { id: 'untracked', get label() { return t('change.group_untracked'); }, changes: [...working.filter(c => c.status === Status.UNTRACKED), ...(state.untrackedChanges || [])] }
  ].filter(group => group.changes.length);
}

function changedFileCount(changeGroups) {
  const files = new Set();
  for (const group of changeGroups) {
    for (const change of group.changes) files.add(change.uri.toString());
  }
  return files.size;
}

function statusLabel(status) {
  if ([Status.INDEX_ADDED, Status.INTENT_TO_ADD].includes(status)) return 'A';
  if ([Status.INDEX_DELETED, Status.DELETED].includes(status)) return 'D';
  if ([Status.INDEX_RENAMED, Status.INDEX_COPIED, Status.INTENT_TO_RENAME].includes(status)) return 'R';
  if (status === Status.UNTRACKED) return '?';
  if (status > Status.TYPE_CHANGED) return 'C';
  return 'M';
}

// Describe each side independently so the caller can use VS Code's Git URI
// provider for revisions and an empty document for absent files.
function comparison(group, change) {
  const current = change.uri;
  const original = change.originalUri || current;
  if (group === 'merge') {
    let left;
    let right;
    switch (change.status) {
      case Status.ADDED_BY_US: right = ':2'; break;
      case Status.ADDED_BY_THEM: right = ':3'; break;
      case Status.DELETED_BY_US: left = ':1'; right = ':3'; break;
      case Status.DELETED_BY_THEM: left = ':1'; right = ':2'; break;
      case Status.BOTH_ADDED:
      case Status.BOTH_MODIFIED: left = ':2'; right = ':3'; break;
      case Status.BOTH_DELETED: left = ':1'; break;
      default: throw new Error(`Unsupported conflict status: ${change.status}`);
    }
    const side = ref => ref ? { git: current, ref } : { empty: true };
    return { left: side(left), right: side(right) };
  }
  if (group === 'untracked' || change.status === Status.UNTRACKED) {
    return { left: { empty: true }, right: { file: current } };
  }
  if (group === 'index') {
    const added = change.status === Status.INDEX_ADDED;
    const deleted = change.status === Status.INDEX_DELETED;
    return {
      left: added ? { empty: true } : { git: original, ref: 'HEAD' },
      right: deleted ? { empty: true } : { git: current, ref: '' }
    };
  }
  return {
    left: change.status === Status.INTENT_TO_ADD ? { empty: true } : { git: current, ref: '' },
    right: change.status === Status.DELETED ? { empty: true } : { file: current }
  };
}

// A rich record preserves the two independent Git sides and conflict paths.
function richComparison(record) {
  const git = (file, ref) => ({ gitPath: file, ref });
  const file = value => ({ filePath: value });
  const empty = { empty: true };
  const current = record.path;
  const original = record.original_path || current;
  if (record.group === 'merge') {
    const stages = record.conflict_stages;
    if (stages.ours && stages.theirs) return { left: git(stages.ours, ':2'), right: git(stages.theirs, ':3') };
    if (stages.base && stages.ours) return { left: git(stages.base, ':1'), right: git(stages.ours, ':2') };
    if (stages.base && stages.theirs) return { left: git(stages.base, ':1'), right: git(stages.theirs, ':3') };
    if (stages.base) return { left: git(stages.base, ':1'), right: empty };
    if (stages.ours) return { left: empty, right: git(stages.ours, ':2') };
    if (stages.theirs) return { left: empty, right: git(stages.theirs, ':3') };
    throw new Error(t('change.no_stages'));
  }
  if (record.group === 'untracked' || record.kind === 'intent_to_add') return { left: empty, right: file(current) };
  if (record.group === 'index') return {
    left: record.kind === 'index_added' ? empty : git(original, 'HEAD'),
    right: record.kind === 'index_deleted' ? empty : git(current, '')
  };
  return { left: git(original, ''), right: record.kind === 'working_deleted' ? empty : file(current) };
}

const conflictStageName = { ':1': 'base', ':2': 'ours', ':3': 'theirs' };
const conflictSideLabel = { base: () => t('change.side_base'), ours: () => t('change.side_ours'), theirs: () => t('change.side_theirs') };
const titleGroup = { index: () => t('change.title_index'), working: () => t('change.title_working'),
  untracked: () => t('change.title_untracked') };

function changeDiffTitle(file, group, left, right) {
  if (group !== 'merge') return t('change.diff_title', { file, group: titleGroup[group]?.() ?? group });
  const label = side => conflictSideLabel[side]?.() ?? t('change.side_absent');
  return t('change.conflict_title', { file, left: label(left), right: label(right) });
}

function richDiffTitle(file, group, plan) {
  return changeDiffTitle(file, group, conflictStageName[plan.left.ref], conflictStageName[plan.right.ref]);
}

function canonicalPath(value) {
  let result;
  try { result = fs.realpathSync.native(value); }
  catch { result = path.resolve(value); }
  return process.platform === 'win32' ? result.toLowerCase() : result;
}

function visibleRepository(repoPath, workspacePaths, identify = canonicalPath) {
  const canonical = identify(repoPath);
  return workspacePaths.some(value => {
    const workspace = identify(value);
    return sameOrInside(workspace, canonical);
  });
}

function isSubmodule(repoPath, filePath, submodules) {
  return (submodules || []).some(submodule => {
    const modulePath = path.resolve(repoPath, submodule.path);
    return sameOrInside(modulePath, filePath) && sameOrInside(filePath, modulePath);
  });
}

module.exports = { Status, RICH_STATUS, canonicalPath, changeDiffTitle, changedFileCount, comparison, groups, isSubmodule, richComparison, richDiffTitle, statusLabel, visibleRepository };
