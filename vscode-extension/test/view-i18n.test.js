'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const Module = require('node:module');
const path = require('node:path');
const vm = require('node:vm');

const extension = path.resolve(__dirname, '..');
const load = Module._load;

function requireWith(mocks, request) {
  Module._load = function(name, ...args) {
    return Object.hasOwn(mocks, name) ? mocks[name] : load.call(this, name, ...args);
  };
  try {
    delete require.cache[require.resolve(request)];
    return require(request);
  } finally { Module._load = load; }
}

const vscode = { Uri: { joinPath: (...parts) => path.join(...parts) } };
const webview = { cspSource: 'test:', asWebviewUri: value => value };
const i18n = require('../src/i18n');

test('webview pages render zh-TW labels and embed only view messages', t => {
  i18n.setLanguage('zh-TW');
  t.after(() => i18n.setLanguage('en'));
  const { getHtml: tree } = requireWith({ vscode }, '../src/webview/html');
  const { getHtml: graph } = requireWith({ vscode }, '../src/graph/html');
  const { getHtml: unified } = requireWith({ vscode }, '../src/unified/html');
  const treePage = tree(webview, extension, 'changes');
  const graphPage = graph(webview, extension);
  const unifiedPage = unified(webview, extension);
  for (const page of [treePage, graphPage, unifiedPage]) assert.match(page, /<html lang="zh-TW">/);
  assert.match(treePage, /aria-label="搜尋變更的檔案" title="搜尋變更的檔案"/);
  assert.match(treePage, /aria-label="Gitpane 變更"/);
  assert.match(graphPage, />收合分支<\/button>/);
  assert.match(unifiedPage, /<h2 id="repositories-title">儲存庫<\/h2>/);
  const embedded = JSON.parse(graphPage.match(/id="gitpane-i18n">(.*?)<\/script>/)[1]);
  assert.equal(embedded.language, 'zh-TW');
  assert.equal(embedded.messages['view.graph.loading'], '正在載入提交圖…');
  assert.ok(Object.keys(embedded.messages).every(key => key.startsWith('view.')));
  i18n.setLanguage('en');
  const reopened = graph(webview, extension);
  const updated = JSON.parse(reopened.match(/id="gitpane-i18n">(.*?)<\/script>/)[1]);
  assert.equal(updated.language, 'en');
  assert.notEqual(updated.messages['view.graph.loading'], embedded.messages['view.graph.loading']);
});

test('translated text cannot break out of page markup', () => {
  const hostile = '"><img>&';
  const { getHtml } = requireWith({ vscode, '../i18n': { language: () => 'en', t: () => hostile, viewMessagesTag: () => '' } },
    '../src/webview/html');
  const page = getHtml(webview, extension);
  assert.ok(!page.includes(hostile));
  assert.match(page, /title="&quot;&gt;&lt;img&gt;&amp;"/);
});

test('webview scripts compose zh-TW labels when they render', t => {
  i18n.setLanguage('zh-TW');
  t.after(() => i18n.setLanguage('en'));
  const context = vm.createContext({});
  context.window = context;
  const data = i18n.viewMessagesTag().match(/id="gitpane-i18n">(.*?)<\/script>/)[1];
  context.document = { getElementById: () => ({ textContent: data }) };
  for (const file of ['i18n/runtime.js', 'webview/repository-label.js', 'webview/rows.js']) {
    vm.runInContext(fs.readFileSync(path.join(extension, 'src', file), 'utf8'), context);
  }
  const repo = { name: 'repo', branch: 'main', dirty: true, ahead: 1, stashCount: 2 };
  const count = context.GitpaneRows.countText({ count: 3, partial: true });
  assert.equal(count, '至少 3 項變更');
  assert.equal(context.GitpaneRepositoryLabel(repo, count), 'repo，main，有變更，至少 3 項變更，2 個儲藏，領先 1');
  assert.equal(context.GitpaneStatusHelp('M'), '已修改的檔案或檔案類型變更');
});
