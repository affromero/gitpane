'use strict';

// Wording for the detail line under a linked worktree row, mirroring Gitpane's
// terminal wording. Dates use the viewer's locale and time zone.
// Loaded before rows.js; exposed as window.GitpaneWorktreeDetails.
(function () {
  const UNITS = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
  const HOUR = 3600;
  const DAY = 24 * HOUR;
  // The largest second count a JavaScript Date can hold.
  const MAX_SECONDS = 8.64e12;
  const UNAVAILABLE = {
    missing: 'the directory is missing',
    unreadable: 'the directory cannot be read',
    not_a_directory: 'the path is not a directory',
    changed: 'the directory was replaced during the scan',
    failed: 'the scan failed',
    cancelled: 'the scan was cancelled'
  };
  const COUNTED = [['unreadable', 'unreadable'], ['vanished', 'vanished'], ['changed', 'changed during scan'],
    ['path_too_long', 'path too long'], ['other', 'other errors']];
  const LIMITS = [['time_limit', 'time limit reached'], ['entry_limit', 'entry limit reached']];

  function bytes(count) {
    let value = count;
    let unit = 0;
    // Half a unit below the next step would otherwise print as "1024".
    while (value >= 1023.5 && unit + 1 < UNITS.length) {
      value /= 1024;
      unit++;
    }
    const digits = unit > 0 && value < 9.95 ? 1 : 0;
    // Ties round to even, as in the terminal interface.
    const number = new Intl.NumberFormat('en-US', { minimumFractionDigits: digits,
      maximumFractionDigits: digits, roundingMode: 'halfEven', useGrouping: false }).format(value);
    return `${number} ${UNITS[unit]}`;
  }

  const validTime = secs => Number.isSafeInteger(secs) && Math.abs(secs) <= MAX_SECONDS;

  function time(secs, timeStyle, { locale, timeZone }) {
    return validTime(secs) ? new Intl.DateTimeFormat(locale, { dateStyle: 'medium', timeStyle, timeZone })
      .format(new Date(secs * 1000)) : 'unknown';
  }

  // With the offset, for places that have room to be unambiguous.
  function exact(secs, options) {
    if (!validTime(secs)) return 'unknown';
    const zone = new Intl.DateTimeFormat('en-US', { timeZone: options.timeZone, timeZoneName: 'longOffset' })
      .formatToParts(new Date(secs * 1000)).find(part => part.type === 'timeZoneName').value;
    return `${time(secs, 'medium', options)} (${zone.replace('GMT', 'UTC')})`;
  }

  function age(at, options) {
    const seconds = Math.max(0, (options.now ?? Math.floor(Date.now() / 1000)) - at);
    const [unit, size] = seconds >= DAY ? ['day', DAY] : seconds >= HOUR ? ['hour', HOUR] : ['minute', 60];
    return new Intl.RelativeTimeFormat(options.locale, { numeric: 'auto' }).format(-Math.floor(seconds / size), unit);
  }

  function createdPart(created, options) {
    const short = secs => time(secs, 'short', options);
    const full = secs => exact(secs, options);
    if (created.state === 'backend_update') {
      return { text: 'created: update backend',
        title: 'The configured Gitpane backend does not report worktree creation times. Update the backend.' };
    }
    const folder = `Folder created: ${validTime(created.folder_at) ? full(created.folder_at) : 'unknown'}`;
    if (created.state === 'recorded') {
      return { text: `created ${short(created.at)}`,
        title: [`Created: ${full(created.at)}`, `Age: ${age(created.at, options)}`,
          'Git\'s record of adding the worktree', folder].join('\n') };
    }
    if (created.state === 'estimated') {
      return { text: `created ≈${short(created.at)}`, title: [`Created: ≈ ${full(created.at)}`,
        `Age: ≈ ${age(created.at, options)}`,
        'Estimate from Git\'s worktree files. A copy or restore can make it later', folder].join('\n') };
    }
    if (created.state === 'uncertain') {
      return { text: 'created uncertain', title: ['Created: uncertain', `Git log starts ${full(created.log_at)}`,
        `Worktree files ${full(created.file_at)}`, folder].join('\n') };
    }
    return { text: 'created unknown', title: ['Created: unknown', folder].join('\n') };
  }

  function measuredLines(usage, options) {
    const issues = [
      ...COUNTED.filter(([key]) => usage.issues[key] > 0).map(([key, what]) => `${usage.issues[key]} ${what}`),
      ...LIMITS.filter(([key]) => usage.issues[key]).map(([, what]) => what)
    ];
    const heading = usage.metric === 'file_length' ? 'File sizes (not disk usage)' : 'Disk usage (estimate)';
    return [
      `${heading}: ${bytes(usage.working_bytes)}`,
      'Files in this worktree, ignored ones too',
      usage.admin_bytes === null ? 'Private Git data: unavailable' : `Plus ${bytes(usage.admin_bytes)} private Git data`,
      ...(usage.linked_elsewhere_bytes > 0 ? [`Not in total: ${bytes(usage.linked_elsewhere_bytes)} ${usage.partial
        ? 'hard-linked, other names not found' : 'hard-linked from outside'}`] : []),
      ...(usage.partial ? [`Partial: ${issues.join(', ') || 'the scan was incomplete'}`] : []),
      ...(usage.other_volume > 0 ? [`Skipped: ${usage.other_volume} on other volumes`] : []),
      ...usage.nested_worktrees.map(nested => `Warning: contains another checkout, ${nested}`),
      ...(usage.root_is_link ? ['This path is a link; its target was measured'] : []),
      'Not counted: shared Git data, link targets',
      'An estimate, not the space removing the worktree would free:',
      'clones, hard links, snapshots and shared Git data can make that much less',
      ...(validTime(usage.measured_at)
        ? [`Measured ${age(usage.measured_at, options)}, ${exact(usage.measured_at, options)}`] : [])
    ];
  }

  function failureText(failure) {
    if (failure.state === 'not_responding') return 'the file system did not respond within the time limit';
    if (failure.reason === 'invalid_config') return `invalid setting ${failure.key || 'in [disk_usage]'}`;
    return failure.message || UNAVAILABLE[failure.reason] || failure.reason;
  }

  function diskPart(disk, options) {
    const usage = disk.value || disk.previous;
    const noun = usage?.metric === 'file_length' ? 'files' : 'disk';
    const part = (text, ...lines) => ({ text: `${noun} ${text}`, title: lines.join('\n') });
    const previous = usage ? measuredLines(usage, options) : [];
    switch (disk.state) {
      case 'backend_update':
        return { text: 'disk: update backend',
          title: 'The configured Gitpane backend cannot measure disk usage. Update the backend.' };
      case 'invalid_config':
        return { text: `disk: invalid ${disk.key}`,
          title: `Disk usage cannot be measured: fix ${disk.key} in Gitpane's configuration.` };
      case 'waiting': return part('waiting…', 'Disk: waiting to be measured', ...previous);
      case 'measuring': return part('measuring…', 'Disk: measuring…', ...previous);
      case 'not_responding': return part('not responding', `Disk: not responding, ${failureText(disk)}`);
      case 'unavailable':
        if (disk.reason === 'invalid_config' && disk.key) return diskPart({ state: 'invalid_config', key: disk.key }, options);
        return part('unavailable', `Disk: unavailable, ${failureText(disk)}`);
      case 'measured':
        return part(`${bytes(usage.working_bytes)}${usage.partial ? ' partial' : ''}` +
          `${disk.failure ? ', recalculation failed' : ''}`,
          ...(disk.failure ? [`Last recalculation failed: ${failureText(disk.failure)}`, 'Previous measurement:'] : []),
          ...previous);
      default: return part('not measured', 'Disk: not measured');
    }
  }

  /** `[{ text, title }]` for the segments a row shows. `options` is for tests. */
  function describe(details, options = {}) {
    return [
      ...(details.created ? [createdPart(details.created, options)] : []),
      ...(details.disk ? [diskPart(details.disk, options)] : [])
    ];
  }

  function line(document, details) {
    const node = document.createElement('span');
    node.className = 'worktree-details';
    describe(details).forEach((part, index) => {
      const segment = document.createElement('span');
      segment.textContent = part.text;
      segment.title = part.title;
      // The age of a measurement is read when the tooltip is asked for.
      segment.addEventListener('mouseenter', () => { segment.title = describe(details)[index].title; });
      node.appendChild(segment);
    });
    return node;
  }

  window.GitpaneWorktreeDetails = { bytes, describe, line };
})();
