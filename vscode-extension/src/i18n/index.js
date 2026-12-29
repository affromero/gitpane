'use strict';

// Extension and webview messages live in locales/ and locales/views/.
// To add a language, add both catalogs, its tag to ALIASES and the `gitpane.language` setting in
// package.json (plus package.nls.<tag>.json for VS Code's own menus).
const fs = require('node:fs');
const path = require('node:path');
const { createTranslator } = require('./runtime');

const FALLBACK = 'en';
const AUTO = 'auto';
// Webview scripts may only use keys below this prefix; only those are embedded.
const VIEW_PREFIX = 'view.';
// Tags, besides a catalog's own, that select it. Longer tags also match.
const ALIASES = { en: ['en'], 'zh-TW': ['zh-tw', 'zh-hant', 'zh-hk', 'zh-mo'] };
const LOCALES = path.join(__dirname, 'locales');

const languages = Object.keys(ALIASES);
const catalogs = new Map();
let translator;
let messagesTag;

function catalog(language) {
  if (!catalogs.has(language)) {
    const file = `${language}.json`;
    const read = (...parts) => JSON.parse(fs.readFileSync(path.join(LOCALES, ...parts), 'utf8'));
    catalogs.set(language, { ...read(file), ...read('views', file) });
  }
  return catalogs.get(language);
}

function matchLanguage(requested) {
  if (typeof requested !== 'string') return undefined;
  const tag = requested.split(/[.@]/, 1)[0].trim().replaceAll('_', '-').toLowerCase();
  return languages.find(language => language.toLowerCase() === tag) ||
    languages.find(language => (ALIASES[language] || []).some(alias => tag === alias || tag.startsWith(`${alias}-`)));
}

// Activates a language, or English when none matches. Returns whether it changed.
function setLanguage(requested) {
  const language = matchLanguage(requested) || FALLBACK;
  if (translator?.language === language) return false;
  messagesTag = undefined;
  translator = createTranslator(language, language === FALLBACK ? [catalog(FALLBACK)] : [catalog(language), catalog(FALLBACK)]);
  return true;
}

function configureLanguage(vscode) {
  const requested = vscode.workspace.getConfiguration('gitpane').get('language', FALLBACK);
  return setLanguage(requested === AUTO ? vscode.env?.language : requested);
}

function viewMessages() {
  const merged = { ...catalog(FALLBACK) };
  const messages = catalog(translator.language);
  // Replace plural forms together so an English singular cannot survive in a
  // language that defines only `.other`.
  for (const key of Object.keys(messages)) {
    if (key.endsWith('.other')) delete merged[`${key.slice(0, -6)}.one`];
  }
  return Object.fromEntries(Object.entries({ ...merged, ...messages }).filter(([key]) => key.startsWith(VIEW_PREFIX)));
}

// Inert JSON for runtime.js. Escaping `<` keeps text from closing the element.
function viewMessagesTag() {
  if (messagesTag) return messagesTag;
  const data = JSON.stringify({ language: translator.language, messages: viewMessages() }).replaceAll('<', '\\u003c');
  messagesTag = `<script type="application/json" id="gitpane-i18n">${data}</script>`;
  return messagesTag;
}

setLanguage(FALLBACK);

module.exports = {
  AUTO,
  FALLBACK,
  configureLanguage,
  language: () => translator.language,
  languages,
  setLanguage,
  t: (key, params) => translator.t(key, params),
  tn: (key, count, params) => translator.tn(key, count, params),
  viewMessagesTag
};
