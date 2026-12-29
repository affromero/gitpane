'use strict';

const vscode = require('vscode');
const { language, t, viewMessagesTag } = require('../i18n');
const { escapeHtml } = require('../webview/html');

function getHtml(webview, extensionUri, sidebar = false) {
  const resource = name => webview.asWebviewUri(
    vscode.Uri.joinPath(extensionUri, 'src', 'graph', name)
  );
  const theme = webview.asWebviewUri(vscode.Uri.joinPath(extensionUri, 'src', 'theme-webview.js'));
  const i18n = webview.asWebviewUri(vscode.Uri.joinPath(extensionUri, 'src', 'i18n', 'runtime.js'));
  return `<!DOCTYPE html>
<html lang="${language()}">
<head>
  <meta charset="UTF-8">
  <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src ${webview.cspSource}; script-src ${webview.cspSource};">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <link rel="stylesheet" href="${resource('styles.css')}">
  <title>${escapeHtml(t('view.graph.document_title'))}</title>
</head>
<body${sidebar ? ' class="sidebar"' : ''}>
  <header class="toolbar">
    <label class="search-label" for="search">${escapeHtml(t('view.graph.search_commits'))}</label>
    <input id="search" type="search" placeholder="${escapeHtml(t('view.graph.search_commits'))}" autocomplete="off" spellcheck="false">
    <button id="search-prev" type="button" title="${escapeHtml(t('view.graph.previous_match'))}" aria-label="${escapeHtml(t('view.graph.previous_commit'))}">↑</button>
    <button id="search-next" type="button" title="${escapeHtml(t('view.graph.next_match'))}" aria-label="${escapeHtml(t('view.graph.next_commit'))}">↓</button>
    <label class="first-parent"><input id="first-parent" type="checkbox"> ${escapeHtml(t('view.graph.first_parent'))}</label>
    <button id="filters" type="button" aria-label="${escapeHtml(t('view.graph.filter_label'))}">${escapeHtml(t('view.graph.filters'))}</button>
    <button id="collapse" type="button" disabled>${escapeHtml(t('view.graph.collapse_branch'))}</button>
    <button id="expand-all" type="button" disabled>${escapeHtml(t('view.graph.expand_all'))}</button>
    <button id="commit-actions" type="button" disabled>${escapeHtml(t('view.menu.commit_actions'))}</button>
    <button id="refresh" type="button" title="${escapeHtml(t('view.graph.refresh'))}" aria-label="${escapeHtml(t('view.graph.refresh'))}">↻</button>
  </header>
  <div id="search-status" class="search-status" role="status" aria-live="polite"></div>
  <div id="graph-status" class="message" role="status" aria-live="polite"></div>
  <div id="theme-status" class="message error" role="alert"></div>
  <div id="graph" class="graph" role="listbox" aria-label="${escapeHtml(t('view.graph.label'))}" tabindex="0"></div>
  <section class="details" aria-label="${escapeHtml(t('view.graph.details'))}">
    <section id="commit-message" aria-labelledby="commit-message-heading" hidden>
      <h2 id="commit-message-heading">${escapeHtml(t('view.graph.commit_message'))}</h2>
      <div id="commit-message-text" class="commit-message-text"></div>
    </section>
    <h2 id="files-heading">${escapeHtml(t('view.graph.commit_files'))}</h2>
    <label class="search-label" for="file-search">${escapeHtml(t('view.graph.search_commit_files'))}</label>
    <input id="file-search" type="search" placeholder="${escapeHtml(t('view.graph.search_files'))}" autocomplete="off" spellcheck="false" disabled>
    <div id="files-status" class="message" role="status" aria-live="polite">${escapeHtml(t('view.graph.select_commit'))}</div>
    <ul id="files" class="files" aria-labelledby="files-heading"></ul>
  </section>
  ${viewMessagesTag()}
  <script src="${i18n}"></script>
  <script src="${theme}"></script>
  <script src="${webview.asWebviewUri(vscode.Uri.joinPath(extensionUri, 'src', 'webview', 'file-menu.js'))}"></script>
  <script src="${resource('comparison.js')}"></script>
  <script src="${resource('view.js')}"></script>
</body>
</html>`;
}

module.exports = { getHtml };
