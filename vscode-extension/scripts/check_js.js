'use strict';

// Zero-dependency static checks for the Gitpane VS Code extension.
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const EXTENSION_ROOT = path.resolve(__dirname, '..');
const MAX_SRC_LINES = 1000;

function walkJs(directory) {
  const files = [];
  if (!fs.existsSync(directory)) return files;
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    const full = path.join(directory, entry.name);
    if (entry.isDirectory()) files.push(...walkJs(full));
    else if (entry.isFile() && entry.name.endsWith('.js')) files.push(full);
  }
  return files.sort();
}

function checkManifest(failures) {
  const manifestPath = path.join(EXTENSION_ROOT, 'package.json');
  let manifest;
  try {
    manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  } catch (error) {
    failures.push(`package.json: invalid JSON: ${error.message}`);
    return;
  }
  for (const field of ['dependencies', 'devDependencies']) {
    if (manifest[field] && Object.keys(manifest[field]).length > 0) {
      failures.push(`package.json: ${field} must remain empty (zero-dependency extension)`);
    }
  }
  for (const field of ['main', 'icon']) {
    const target = manifest[field];
    if (typeof target !== 'string' || !fs.existsSync(path.join(EXTENSION_ROOT, target))) {
      failures.push(`package.json: ${field} target is missing (${target})`);
    }
  }
}

function checkSyntax(file, source, failures) {
  const relative = path.relative(EXTENSION_ROOT, file);
  const body = source.startsWith('#!') ? source.slice(source.indexOf('\n') + 1) : source;
  try {
    new vm.Script(`(function(){${body}\n})`, { filename: relative });
  } catch (error) {
    failures.push(`${relative}: syntax error: ${error.message}`);
  }
}

function checkSourceRules(file, source, failures) {
  const relative = path.relative(EXTENSION_ROOT, file);
  const lines = source.split('\n');
  if (lines.length >= MAX_SRC_LINES) {
    failures.push(`${relative}: ${lines.length} lines (limit < ${MAX_SRC_LINES})`);
  }
  const head = lines.slice(0, 5).join('\n');
  if (!head.includes("'use strict';")) {
    failures.push(`${relative}: missing 'use strict'; directive near top of file`);
  }
  lines.forEach((line, index) => {
    const trimmed = line.trim();
    if (trimmed.startsWith('//') || trimmed.startsWith('*')) return;
    if (/\bconsole\.(?:log|debug)\s*\(/.test(line) || /\bdebugger\s*;/.test(line)) {
      failures.push(`${relative}:${index + 1}: debug statement found`);
    }
  });
}

function main() {
  const failures = [];
  checkManifest(failures);
  const srcFiles = walkJs(path.join(EXTENSION_ROOT, 'src'));
  const allFiles = [
    ...srcFiles,
    ...walkJs(path.join(EXTENSION_ROOT, 'test')),
    ...walkJs(path.join(EXTENSION_ROOT, 'scripts'))
  ];
  for (const file of allFiles) {
    const source = fs.readFileSync(file, 'utf8');
    checkSyntax(file, source, failures);
  }
  for (const file of srcFiles) {
    const source = fs.readFileSync(file, 'utf8');
    checkSourceRules(file, source, failures);
  }
  if (failures.length) {
    for (const failure of failures) process.stderr.write(`${failure}\n`);
    process.exitCode = 1;
    return;
  }
  process.stdout.write(`Checked ${allFiles.length} JS files (${srcFiles.length} under src/) and package.json: ok\n`);
}

main();
