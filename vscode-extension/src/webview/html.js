'use strict';

const vscode = require('vscode');
const { language, t, viewMessagesTag } = require('../i18n');

// For translated messages used as HTML text or a quoted attribute value.
const escapeHtml = value => value.replaceAll('&', '&amp;').replaceAll('"', '&quot;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');

function getHtml(webview, extensionUri, mode = 'repositories') {
  const resource = name => webview.asWebviewUri(
    vscode.Uri.joinPath(extensionUri, 'src', 'webview', name)
  );
  const stylesheet = resource('styles.css');
  const script = resource('view.js');
  const theme = webview.asWebviewUri(vscode.Uri.joinPath(extensionUri, 'src', 'theme-webview.js'));
  const i18n = webview.asWebviewUri(vscode.Uri.joinPath(extensionUri, 'src', 'i18n', 'runtime.js'));
  return `<!DOCTYPE html>
<html lang="${language()}">
<head>
  <meta charset="UTF-8">
  <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src ${webview.cspSource}; script-src ${webview.cspSource};">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <link rel="stylesheet" href="${stylesheet}">
  <title>Gitpane</title>
</head>
<body data-view="${mode === 'changes' ? 'changes' : 'repositories'}">
  <div id="messages" aria-live="polite"></div>
  <div class="search-toolbar">
    <button id="start-search" type="button" aria-label="${escapeHtml(t('view.search.changed_files'))}" title="${escapeHtml(t('view.search.changed_files'))}">⌕</button>
    <div id="search-box" hidden>
      <label class="search-label" for="file-search">${escapeHtml(t('view.search.changed_files'))}</label>
      <input id="file-search" type="search" placeholder="${escapeHtml(t('view.search.changed_files'))}" autocomplete="off" spellcheck="false">
      <button id="search-prev" type="button" aria-label="${escapeHtml(t('view.search.previous_file'))}" title="${escapeHtml(t('view.search.previous_file'))}" disabled>↑</button>
      <button id="search-next" type="button" aria-label="${escapeHtml(t('view.search.next_file'))}" title="${escapeHtml(t('view.search.next_file'))}" disabled>↓</button>
      <div id="search-status" role="status" aria-live="polite"></div>
    </div>
  </div>
  <div id="repositories" role="tree" aria-label="${mode === 'changes' ? escapeHtml(t('view.tree.changes_label')) : escapeHtml(t('view.tree.repositories_label'))}"></div>
  ${viewMessagesTag()}
  <script src="${i18n}"></script>
  <script src="${theme}"></script>
  <script src="${resource('file-menu.js')}"></script>
  <script src="${resource('stash-files.js')}"></script>
  <script src="${resource('repository-label.js')}"></script>
  <script src="${resource('worktree-details.js')}"></script>
  <script src="${resource('rows.js')}"></script>
  <script src="${resource('column-resize.js')}"></script>
  <script src="${script}"></script>
</body>
</html>`;
}

module.exports = { escapeHtml, getHtml };
