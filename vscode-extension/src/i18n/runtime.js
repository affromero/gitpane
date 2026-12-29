'use strict';

// Message lookup shared by the extension host and the webviews. Webviews load
// this file before their own scripts and read the messages that html.js embeds
// in the page; they use the resulting window.GitpaneI18n.
(root => {
  // Values are inserted in one pass, so braces inside a branch or file name are
  // never expanded. Unknown placeholders stay visible.
  function interpolate(message, params) {
    if (!params) return message;
    return message.replace(/\{(\w+)\}/g, (placeholder, name) =>
      Object.hasOwn(params, name) ? String(params[name]) : placeholder);
  }

  // Catalogs are ordered by preference: the active language, then the fallback.
  function createTranslator(language, catalogs) {
    const find = keys => {
      for (const catalog of catalogs) {
        for (const key of keys) if (Object.hasOwn(catalog, key)) return catalog[key];
      }
      return undefined;
    };
    return {
      language,
      t: (key, params) => interpolate(find([key]) ?? key, params),
      // A language without plural forms defines only `<key>.other`.
      tn: (key, count, params) => interpolate(
        find(count === 1 ? [`${key}.one`, `${key}.other`] : [`${key}.other`]) ?? key, { count, ...params })
    };
  }

  if (typeof module === 'object' && module.exports) module.exports = { createTranslator };
  else {
    const data = document.getElementById('gitpane-i18n');
    const { language, messages } = data ? JSON.parse(data.textContent) : { language: 'en', messages: {} };
    root.GitpaneI18n = createTranslator(language, [messages]);
  }
})(globalThis);
