'use strict';

window.GitpaneComparisonView = function ({ document, post, renderGraph, updateComparison }) {
  const { t } = window.GitpaneI18n;
  let state;
  let fileRenderLimit = 500;
  const FILE_RENDER_BATCH = 500;
  const section = document.createElement('section');
  section.className = 'comparison';
  section.hidden = true;
  section.setAttribute('aria-label', t('view.comparison.region'));
  const target = document.createElement('div');
  target.className = 'comparison-target';
  const bar = document.createElement('div');
  bar.className = 'comparison-bar';
  const status = document.createElement('div');
  status.setAttribute('role', 'status');
  status.setAttribute('aria-live', 'polite');
  const from = document.createElement('button');
  const to = document.createElement('button');
  const fromSelected = document.createElement('button');
  const toSelected = document.createElement('button');
  const browseFrom = document.createElement('button');
  const browseTo = document.createElement('button');
  const swap = document.createElement('button');
  const clear = document.createElement('button');
  const refresh = document.createElement('button');
  for (const [button, label] of [[browseFrom, t('view.comparison.browse_from')], [browseTo, t('view.comparison.browse_to')],
    [fromSelected, t('view.comparison.set_from')], [toSelected, t('view.comparison.set_to')],
    [swap, t('view.comparison.swap')], [clear, t('view.comparison.clear')], [refresh, t('view.comparison.refresh')]]) {
    button.type = 'button'; button.textContent = label; bar.appendChild(button);
  }
  from.type = to.type = 'button';
  bar.prepend(from, to);
  const modeLabel = document.createElement('label');
  modeLabel.textContent = t('view.comparison.mode');
  const mode = document.createElement('select');
  for (const [value, label] of [['endpoints', t('view.comparison.mode_endpoints')], ['common_ancestor', t('view.comparison.mode_common_ancestor')]]) {
    const option = document.createElement('option'); option.value = value; option.textContent = label; mode.appendChild(option);
  }
  modeLabel.appendChild(mode);
  bar.appendChild(modeLabel);
  const heading = document.createElement('h2'); heading.textContent = t('view.comparison.files');
  const searchLabel = document.createElement('label'); searchLabel.textContent = t('view.comparison.search');
  const search = document.createElement('input'); search.type = 'search'; searchLabel.appendChild(search);
  const files = document.createElement('ul'); files.className = 'files';
  const results = document.createElement('section');
  results.className = 'comparison-results'; results.hidden = true;
  results.setAttribute('aria-label', t('view.comparison.files'));
  section.append(target, bar, status);
  results.append(heading, searchLabel, files);
  const graph = document.getElementById('graph');
  graph.before(section); graph.after(results);
  from.addEventListener('click', () => post({ type: 'comparisonPick', which: 'from' }));
  to.addEventListener('click', () => post({ type: 'comparisonPick', which: 'to' }));
  browseFrom.addEventListener('click', () => post({ type: 'comparisonBrowse', which: 'from' }));
  browseTo.addEventListener('click', () => post({ type: 'comparisonBrowse', which: 'to' }));
  fromSelected.addEventListener('click', () => post({ type: 'comparisonSetSelected', which: 'from' }));
  toSelected.addEventListener('click', () => post({ type: 'comparisonSetSelected', which: 'to' }));
  swap.addEventListener('click', () => post({ type: 'comparisonSwap' }));
  clear.addEventListener('click', () => post({ type: 'comparisonClear' }));
  refresh.addEventListener('click', () => post({ type: 'comparisonRefresh' }));
  mode.addEventListener('change', () => post({ type: 'comparisonMode', mode: mode.value }));
  search.addEventListener('input', () => { fileRenderLimit = FILE_RENDER_BATCH; renderFiles(); });
  files.addEventListener('click', event => {
    const button = event.target.closest('.file');
    if (!button || !files.contains(button) || !button.dataset.fileId) return;
    post({ type: 'openComparisonFile', id: button.dataset.fileId });
  });

  function renderFiles() {
    files.replaceChildren();
    const query = search.value.toLocaleLowerCase();
    const matches = [];
    for (const file of state?.files || []) {
      if (`${file.path} ${file.old_path || ''}`.toLocaleLowerCase().includes(query)) matches.push(file);
    }
    const fragment = document.createDocumentFragment();
    const limit = Math.min(matches.length, fileRenderLimit);
    for (let index = 0; index < limit; index++) {
      const file = matches[index];
      const item = document.createElement('li');
      const button = document.createElement('button');
      button.type = 'button'; button.className = 'file';
      button.dataset.fileId = file.id;
      const text = file.old_path ? `${file.old_path} → ${file.path}` : file.path;
      button.textContent = file.is_submodule ? t('view.comparison.submodule_file', { status: file.status, path: text }) :
        `${file.status} ${text}`;
      item.appendChild(button); fragment.appendChild(item);
    }
    if (matches.length > limit) {
      const moreItem = document.createElement('li');
      const moreButton = document.createElement('button');
      moreButton.type = 'button';
      moreButton.className = 'more-files';
      moreButton.textContent = t('view.graph.more_files', { count: matches.length - limit });
      moreButton.addEventListener('click', () => { fileRenderLimit += FILE_RENDER_BATCH; renderFiles(); });
      moreItem.appendChild(moreButton);
      fragment.appendChild(moreItem);
    }
    files.appendChild(fragment);
  }

  function label(which, endpoint) {
    if (!endpoint) return which === 'from' ? t('view.comparison.from_empty') : t('view.comparison.to_empty');
    const params = { revision: endpoint.revision, oid: endpoint.oid.slice(0, 8) };
    return [which === 'from' ? t('view.comparison.from_value', params) : t('view.comparison.to_value', params),
      ...(endpoint.moved ? [t('view.comparison.moved')] : []),
      ...(endpoint.error ? [t('view.comparison.unavailable')] : [])].join(' · ');
  }

  function receive(value) {
    if (value?.type !== 'comparisonState') return false;
    const wasEnabled = !!state;
    const endpointsChanged = state?.from?.oid !== value.from?.oid || state?.to?.oid !== value.to?.oid;
    const filesChanged = JSON.stringify(state?.files) !== JSON.stringify(value.files);
    state = value;
    section.hidden = results.hidden = false;
    document.body.classList.add('comparing');
    const dirty = value.dirty === true ? t('view.comparison.excluded') :
      value.dirty === false ? t('view.comparison.clean') : t('view.comparison.tree_unknown');
    target.textContent = [value.repoName, value.repoPath, value.head, dirty].filter(Boolean).join(' · ');
    from.textContent = label('from', value.from); to.textContent = label('to', value.to);
    mode.value = value.mode || 'endpoints';
    status.textContent = value.error || (value.loading ? t('view.comparison.comparing') : value.from && value.to ?
      (!value.hasResult ? t('view.comparison.incomplete') :
        value.files?.length ? t('view.comparison.changed', { count: value.files.length }) : t('view.comparison.no_files')) :
      t('view.comparison.select_two'));
    swap.disabled = clear.disabled = refresh.disabled = !!value.loading;
    if (filesChanged) {
      fileRenderLimit = FILE_RENDER_BATCH;
      renderFiles();
    }
    if (!wasEnabled) renderGraph();
    else if (endpointsChanged) (updateComparison || renderGraph)();
    return true;
  }

  function decorate(item, row) {
    if (!state || row.collapsed) return;
    const suffixes = [];
    for (const [name, endpoint, text, suffix] of [
      ['from', state.from, t('view.comparison.badge_from'), t('view.comparison.from_endpoint')],
      ['to', state.to, t('view.comparison.badge_to'), t('view.comparison.to_endpoint')]]) {
      if (endpoint?.oid !== row.oid) continue;
      const badge = document.createElement('span'); badge.className = `comparison-${name}`;
      badge.textContent = text; item.appendChild(badge);
      suffixes.push(suffix);
    }
    if (suffixes.length) item.dataset.comparisonLabelText = suffixes.join(t('view.list_separator'));
  }

  return { receive, decorate, enabled: () => !!state };
};
