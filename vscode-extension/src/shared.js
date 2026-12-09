'use strict';

const path = require('node:path');

const SHA256_HEX = /^[a-f0-9]{64}$/;
const OID_HEX = /^[a-f0-9]{40,64}$/;
const ANY_CASE_OID_HEX = /^[a-f0-9]{40,64}$/i;
const UTF8_DECODER = new TextDecoder('utf-8', { fatal: true });

function isSha256Hex(value) {
  return typeof value === 'string' && SHA256_HEX.test(value);
}

function isOidHex(value) {
  return typeof value === 'string' && OID_HEX.test(value);
}

function isAnyCaseOidHex(value) {
  return typeof value === 'string' && ANY_CASE_OID_HEX.test(value);
}

function cleanQuickPickText(value) {
  return value.replace(/[\x00-\x1f\x7f\u202a-\u202e\u2066-\u2069]/g, ' ').replace(/\$\(/g, '＄(');
}

function sameOrInside(parent, child) {
  const relative = path.relative(parent, child);
  return relative !== '..' && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative);
}

async function runWithConcurrency(items, limit, action) {
  let next = 0;
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, async () => {
    while (next < items.length) {
      const item = items[next++];
      await action(item);
    }
  }));
}

function createLimiter(limit) {
  let active = 0;
  let closedError;
  const waiters = [];
  const acquire = () => {
    if (closedError) return Promise.reject(closedError);
    if (active < limit) {
      active++;
      return Promise.resolve();
    }
    return new Promise((resolve, reject) => waiters.push({ resolve, reject }));
  };
  const release = () => {
    const next = waiters.shift();
    if (next) next.resolve();
    else active--;
  };
  return {
    async run(task) {
      await acquire();
      if (closedError) {
        release();
        throw closedError;
      }
      try { return await task(); }
      finally { release(); }
    },
    dispose(error = new Error('Operation cancelled.')) {
      closedError = error;
      for (const waiter of waiters.splice(0)) waiter.reject(error);
    }
  };
}

module.exports = {
  UTF8_DECODER,
  cleanQuickPickText,
  createLimiter,
  isAnyCaseOidHex,
  isOidHex,
  isSha256Hex,
  runWithConcurrency,
  sameOrInside
};
