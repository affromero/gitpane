'use strict';

const BACKEND_ITEMS = Object.freeze([
  Object.freeze({ label: 'tmux', kind: 'tmux' }),
  Object.freeze({ label: 'herdr (legacy)', kind: 'herdr' }),
  Object.freeze({ label: 'Herdr core', kind: 'herdr-core' }),
  Object.freeze({ label: 'Herdr desktop', kind: 'herdr-app' }),
  Object.freeze({ label: 'Rex', kind: 'rex' }),
  Object.freeze({ label: 'Orca', kind: 'orca' }),
]);

const BACKEND_IDS = Object.freeze(BACKEND_ITEMS.map(item => item.kind));
const SETTING_VALUES = Object.freeze(['auto', ...BACKEND_IDS]);

function isBackendId(value) {
  return typeof value === 'string' && BACKEND_IDS.includes(value);
}

function isSettingValue(value) {
  return typeof value === 'string' && SETTING_VALUES.includes(value);
}

function settingErrorMessage() {
  const list = SETTING_VALUES.slice(0, -1).join(', ');
  const last = SETTING_VALUES[SETTING_VALUES.length - 1];
  return `Choose ${list}, or ${last} for gitpane.sessionBackend.`;
}

function backendItems() {
  return BACKEND_ITEMS.map(item => ({ label: item.label, kind: item.kind }));
}

module.exports = {
  BACKEND_IDS,
  BACKEND_ITEMS,
  SETTING_VALUES,
  isBackendId,
  isSettingValue,
  settingErrorMessage,
  backendItems,
};
