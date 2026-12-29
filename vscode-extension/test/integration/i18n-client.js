'use strict';

// The messages and lookup script that html.js puts ahead of the webview scripts,
// for tests that assemble their own page.
const fs = require('node:fs');
const path = require('node:path');
const { viewMessagesTag } = require('../../src/i18n');

const runtime = fs.readFileSync(path.resolve(__dirname, '../../src/i18n/runtime.js'), 'utf8');

module.exports = nonce => `${viewMessagesTag()}<script${nonce ? ` nonce="${nonce}"` : ''}>${runtime}</script>`;
