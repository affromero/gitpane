'use strict';

const { t } = require('./i18n');

const BACKEND_ITEMS = Object.freeze([
  Object.freeze({ label: 'tmux', kind: 'tmux' }),
  Object.freeze({ label: 'herdr (legacy)', kind: 'herdr' }),
  Object.freeze({ label: 'Herdr core', kind: 'herdr-core' }),
  Object.freeze({ label: 'Herdr desktop', kind: 'herdr-app' }),
  Object.freeze({ label: 'Rex', kind: 'rex' }),
  Object.freeze({ label: 'Orca', kind: 'orca' }),
  Object.freeze({ label: 'cmux', kind: 'cmux' }),
  Object.freeze({ label: 'Zellij', kind: 'zellij' }),
  Object.freeze({ label: 'WezTerm', kind: 'wezterm' }),
  Object.freeze({ label: 'Kitty', kind: 'kitty' }),
]);

const MUX_ENV_VARS = Object.freeze([
  'TMUX', 'TMUX_PANE',
  'HERDR_ENV', 'HERDR_PANE_ID', 'HERDR_TAB_ID', 'HERDR_WORKSPACE_ID', 'HERDR_SOCKET_PATH', 'HC_TERMINAL_ID',
  'REX_BLOCK', 'REX_SESSION', 'REX_SERVER', 'REX_BIN_DIR',
  'ORCA_TERMINAL_HANDLE', 'ORCA_PANE_KEY', 'ORCA_WORKSPACE_ID', 'ORCA_WORKTREE_ID',
  'ORCA_CLI_COMMAND', 'ORCA_ENVIRONMENT', 'ORCA_PAIRING_CODE',
  'CMUX_WORKSPACE_ID', 'CMUX_SURFACE_ID', 'CMUX_SOCKET_PATH',
  'ZELLIJ', 'ZELLIJ_SESSION_NAME', 'ZELLIJ_PANE_ID',
  'WEZTERM_PANE', 'WEZTERM_UNIX_SOCKET',
  'KITTY_WINDOW_ID', 'KITTY_LISTEN_ON',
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
  return t('session.setting_invalid', { list, last });
}

function backendItems() {
  return BACKEND_ITEMS.map(item => ({
    label: item.kind === 'herdr' ? t('session.herdr_legacy') : item.label, kind: item.kind }));
}

module.exports = {
  BACKEND_IDS,
  BACKEND_ITEMS,
  MUX_ENV_VARS,
  SETTING_VALUES,
  isBackendId,
  isSettingValue,
  settingErrorMessage,
  backendItems,
};
