'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const i18n = require('../src/i18n');
const { createTranslator } = require('../src/i18n/runtime');
const { ViewSettings } = require('../src/settings');
const manifest = require('../package.json');

const ROOT = path.join(__dirname, '..');
const SRC = path.join(ROOT, 'src');
const LOCALES = path.join(SRC, 'i18n', 'locales');
const readJson = file => JSON.parse(fs.readFileSync(file, 'utf8'));
function readCatalog(tag) {
  const host = readJson(path.join(LOCALES, `${tag}.json`));
  const view = readJson(path.join(LOCALES, 'views', `${tag}.json`));
  assert.ok(Object.keys(host).every(key => !key.startsWith('view.')), tag);
  assert.ok(Object.keys(view).every(key => key.startsWith('view.')), tag);
  return { ...host, ...view };
}
const english = readCatalog('en');
const placeholders = message => [...new Set(message.match(/\{\w+\}/g) || [])].sort();
const pluralBase = key => key.replace(/\.(one|other)$/, '');

function sources(directory = SRC) {
  return fs.readdirSync(directory, { withFileTypes: true }).flatMap(entry => {
    const full = path.join(directory, entry.name);
    if (entry.isDirectory()) return entry.name === 'i18n' ? [] : sources(full);
    return entry.name.endsWith('.js') ? [full] : [];
  });
}

// Every script that runs in a page: the webview folders without their host-side HTML builders.
const isWebviewScript = file => {
  const relative = path.relative(SRC, file).split(path.sep).join('/');
  return relative === 'theme-webview.js' ||
    (/^(webview|graph|unified)\//.test(relative) && !relative.endsWith('/html.js'));
};

function calls(file) {
  return [...fs.readFileSync(file, 'utf8').matchAll(/(?<![\w$.])(tn?)\(\s*(['"])([^'"\\\n]+)\2/g)]
    .map(match => ({ file: path.relative(ROOT, file), plural: match[1] === 'tn', key: match[3] }));
}

test('every catalog matches the English keys and placeholders without blanks', () => {
  for (const language of i18n.languages) {
    const messages = readCatalog(language);
    for (const key of Object.keys(english).filter(name => !name.endsWith('.one'))) {
      assert.ok(Object.hasOwn(messages, key), `${language} missing ${key}`);
    }
    assert.deepEqual([...new Set(Object.keys(messages).map(pluralBase))].sort(),
      [...new Set(Object.keys(english).map(pluralBase))].sort(), `${language} keys`);
    for (const [key, message] of Object.entries(messages)) {
      assert.ok(typeof message === 'string' && message.trim(), `${language} ${key} is blank`);
      const reference = english[key] ?? english[`${pluralBase(key)}.other`];
      assert.ok(reference !== undefined, `${language} ${key} has no English message`);
      assert.deepEqual(placeholders(message), placeholders(reference), `${language} ${key} placeholders`);
    }
  }
});

test('the language setting offers every catalog and auto', () => {
  const setting = manifest.contributes.configuration.properties['gitpane.language'];
  for (const directory of [LOCALES, path.join(LOCALES, 'views')]) {
    const resources = fs.readdirSync(directory).filter(name => name.endsWith('.json')).sort();
    assert.deepEqual(resources, i18n.languages.map(tag => `${tag}.json`).sort());
  }
  assert.deepEqual([...setting.enum].sort(), [...i18n.languages, i18n.AUTO].sort());
  assert.equal(setting.default, i18n.FALLBACK);
  assert.equal(setting.enumDescriptions.length, setting.enum.length);
  assert.equal(setting.enumItemLabels.length, setting.enum.length);
});

test('manifest placeholders and every translation file agree', () => {
  const used = [...new Set([...JSON.stringify(manifest).matchAll(/"%([^"%]+)%"/g)].map(match => match[1]))].sort();
  const files = fs.readdirSync(ROOT).filter(name => /^package\.nls(?:\..+)?\.json$/.test(name));
  const expected = i18n.languages.map(tag => tag === i18n.FALLBACK ? 'package.nls.json' :
    `package.nls.${tag.toLowerCase()}.json`);
  assert.deepEqual(files.sort(), expected.sort());
  for (const file of files) {
    const messages = readJson(path.join(ROOT, file));
    assert.deepEqual(Object.keys(messages).sort(), used, file);
    for (const [key, message] of Object.entries(messages)) assert.ok(message.trim(), `${file} ${key} is blank`);
  }
});

test('source lookups and the English catalog cover each other', () => {
  const used = new Set();
  const missing = [];
  for (const { file, plural, key } of sources().flatMap(calls)) {
    const names = plural ? [`${key}.one`, `${key}.other`] : [key];
    names.forEach(name => used.add(name));
    if (!Object.hasOwn(english, plural ? `${key}.other` : key)) missing.push(`${file}: ${key}`);
  }
  assert.deepEqual(missing, [], 'keys used in source but absent from en.json');
  assert.deepEqual(Object.keys(english).filter(key => !used.has(key)), [], 'unused keys in en.json');
});

test('webview scripts use only the keys embedded in pages', () => {
  const outside = sources().filter(isWebviewScript).flatMap(calls).filter(call => !call.key.startsWith('view.'));
  assert.deepEqual(outside, []);
});

test('lookup falls back to English then the key, picks plurals and interpolates once', () => {
  const translator = createTranslator('xx', [
    { greeting: 'hi {name}', 'files.other': '{count} F' },
    { greeting: 'hello {name}', only: 'english', 'files.one': '1 file', 'files.other': '{count} files',
      'rows.one': '{count} row', 'rows.other': '{count} rows' }
  ]);
  assert.equal(translator.t('only'), 'english');
  assert.equal(translator.t('absent.key'), 'absent.key');
  assert.equal(translator.t('greeting', { name: '{count}', count: 9 }), 'hi {count}');
  assert.equal(translator.t('greeting'), 'hi {name}');
  assert.equal(translator.tn('files', 1), '1 F');
  assert.equal(translator.tn('files', 3), '3 F');
  assert.equal(translator.tn('rows', 1), '1 row');
  assert.equal(translator.tn('rows', 2), '2 rows');
  assert.equal(translator.tn('absent', 2), 'absent');
});

test('Traditional Chinese tags select zh-TW and other tags select English', t => {
  t.after(() => i18n.setLanguage(i18n.FALLBACK));
  for (const [requested, expected] of [
    ['zh-TW', 'zh-TW'], ['zh-tw', 'zh-TW'], ['zh_TW', 'zh-TW'], ['zh-Hant', 'zh-TW'], ['zh-Hant-HK', 'zh-TW'],
    ['zh_TW.UTF-8', 'zh-TW'], ['zh-TW-x-office', 'zh-TW'], ['zh_HK@traditional', 'zh-TW'],
    ['zh-CN', 'en'], ['zh-Hans', 'en'], ['fr', 'en'], ['', 'en'], [undefined, 'en']
  ]) {
    i18n.setLanguage(requested);
    assert.equal(i18n.language(), expected, String(requested));
  }
});

test('changing the language setting switches text and reloads open views', t => {
  t.after(() => i18n.setLanguage(i18n.FALLBACK));
  let configured = i18n.FALLBACK;
  let changed;
  const reloaded = [];
  const disposable = { dispose() {} };
  const vscode = {
    env: { language: 'zh-tw' },
    workspace: {
      getConfiguration: () => ({ get: (key, fallback) => key === 'language' ? configured : fallback }),
      onDidChangeConfiguration(listener) { changed = listener; return disposable; }
    },
    commands: { registerCommand: () => disposable },
    window: { showErrorMessage: message => assert.fail(message) }
  };
  const view = { configureView() {} };
  const settings = new ViewSettings(vscode, { extension: { id: 'fixture' } },
    { configureView() {}, setSortOrder() {} },
    { ...view, workspaceViews: { relocalize: () => reloaded.push('views') } },
    { ...view, relocalize: () => reloaded.push('graph') });
  t.after(() => settings.dispose());
  const change = value => {
    configured = value;
    changed({ affectsConfiguration: key => key === 'gitpane.language' });
  };
  const englishText = i18n.t('graph.select_repository');
  assert.equal(englishText, english['graph.select_repository']);

  change('zh-TW');
  assert.equal(i18n.language(), 'zh-TW');
  assert.notEqual(i18n.t('graph.select_repository'), englishText);
  const active = i18n.t('tasks.filter_active');
  assert.notEqual(active, i18n.t('tasks.readiness_in_progress'));
  assert.equal(i18n.t('view.activity.filter_active'), active);
  assert.equal(i18n.t('view.unified.filter_active'), active);
  assert.deepEqual(reloaded, ['views', 'graph']);

  change('auto');
  assert.equal(i18n.language(), 'zh-TW');
  assert.equal(reloaded.length, 2, 'the same effective language must not reload');

  change('en');
  assert.equal(i18n.t('graph.select_repository'), englishText);
  assert.equal(reloaded.length, 4);

  vscode.env.language = 'de';
  change('auto');
  assert.equal(i18n.language(), 'en');
});
