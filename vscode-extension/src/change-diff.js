'use strict';

const fs = require('node:fs');
const { richComparison, richDiffTitle } = require('./model');
const { scopedFile, validRecord } = require('./change-pager');
const { statusRevision } = require('./link-documents');
const { createLiveGitSide, createLiveWorkingSide } = require('./git-side-documents');

function changeDiffRenderer({ vscode, provider, tree, backend, links, extensionUri, remainingChange }) {
  return async function render(node, selectedGuard, dispatch) {
    const current = () => {
      if (node.external) return !!provider.currentChange(node);
      const repo = tree.git.repositories.find(item => item.rootUri.toString() === node.repo.rootUri.toString());
      if (!repo || !tree.isCurrentRepository(repo, node.repoToken)) return false;
      if (!node.parentWorktree) return true;
      const parent = tree.git.repositories.find(item => item.rootUri.toString() === node.parentWorktree.repoKey);
      return !!parent && tree.isCurrentRepository(parent, node.parentWorktree.repoToken) &&
        tree.workspaceWorktrees(parent).some(item => item.path === node.parentWorktree.path) &&
        tree.worktreeRepository(parent, node.parentWorktree.path)?.rootUri.toString() === repo.rootUri.toString();
    };
    const plan = richComparison(node.record);
    const empty = node.change.uri.with({ scheme: 'gitpane-empty', query: '' });
    const verify = async () => {
      const result = await backend.verifyChanges(node.repo.rootUri.fsPath, node.record);
      return validRecord(result?.change) && JSON.stringify(result.change) === JSON.stringify(node.record);
    };
    const resolve = async side => {
      if (side.empty) return empty;
      if (side.gitPath) {
        const repoIdentity = node.external ? provider.externalOwners.get(node.ownerId)?.status?.repo_identity :
          tree.backendStatuses.get(node.repo.rootUri.toString())?.repo_identity;
        return createLiveGitSide({ vscode, links, backend, repo: node.repo, repoIdentity, repoToken: node.repoToken,
          side, current, revision: () => tree.contentRevision(node.repo), contextKey: JSON.stringify(node.parentWorktree || null), restore: !node.external && !node.parentWorktree ? { record: node.record, which: side === plan.left ? 'left' : 'right' } : undefined });
      }
      if (node.external) {
        const repoIdentity = provider.externalOwners.get(node.ownerId)?.status?.repo_identity;
        return createLiveWorkingSide({ vscode, links, backend, repo: node.repo, repoIdentity,
          repoToken: node.repoToken, side, current });
      }
      const target = scopedFile(node.repo.rootUri.fsPath, side.filePath);
      if (side.filePath) {
        const stat = fs.lstatSync(target);
        if (stat.isSymbolicLink()) {
          const revision = statusRevision(() => tree.backendStatuses.get(node.repo.rootUri.toString()), side.filePath);
          return links.create(vscode.Uri.file(target), node.repo.rootUri.fsPath, side.filePath,
            current, verify, revision);
        }
        if (!stat.isFile()) throw new Error('The changed file is unavailable.');
      }
      const uri = vscode.Uri.file(target);
      return uri;
    };
    const leftSide = await resolve(plan.left);
    if (!selectedGuard()) return;
    const right = await resolve(plan.right);
    if (!selectedGuard()) return;
    const imageAddition = node.group === 'untracked' && plan.left.empty &&
      (right.scheme === 'file' || right.scheme === 'gitpane-blob') && /\.(png|gif|jpe?g)$/i.test(node.record.path);
    const left = imageAddition ? vscode.Uri.joinPath(extensionUri, 'media', 'empty.png') : leftSide;
    const title = richDiffTitle(node.change.uri.fsPath, node.group, plan);
    if (!selectedGuard() || !current() || !await dispatch(left, right, title)) return false;
    remainingChange.remember(left, right, node, current, render);
    return true;
  };
}

module.exports = { changeDiffRenderer };
