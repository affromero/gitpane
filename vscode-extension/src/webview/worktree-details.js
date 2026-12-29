'use strict';

// Wording for the detail line under a linked worktree row, mirroring Gitpane's
// terminal wording. Dates use the viewer's locale and time zone.
// Loaded before rows.js; exposed as window.GitpaneWorktreeDetails.
(function () {
  const { t, language } = window.GitpaneI18n;
  const UNITS = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
  const HOUR = 3600;
  const DAY = 24 * HOUR;
  // The largest second count a JavaScript Date can hold.
  const MAX_SECONDS = 8.64e12;
  const UNAVAILABLE = {
    missing: t('view.worktree.missing_dir'),
    unreadable: t('view.worktree.unreadable_dir'),
    not_a_directory: t('view.worktree.not_dir'),
    changed: t('view.worktree.replaced_dir'),
    failed: t('view.worktree.failed'),
    cancelled: t('view.worktree.cancelled')
  };
  const COUNTED = [['unreadable', t('view.worktree.unreadable')], ['vanished', t('view.worktree.vanished')], ['changed', t('view.worktree.changed')],
    ['path_too_long', t('view.worktree.long_path')], ['other', t('view.worktree.other_errors')]];
  const LIMITS = [['time_limit', t('view.worktree.time_limit')], ['entry_limit', t('view.worktree.entry_limit')]];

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
      .format(new Date(secs * 1000)) : t('view.worktree.unknown');
  }

  // With the offset, for places that have room to be unambiguous.
  function exact(secs, options) {
    if (!validTime(secs)) return t('view.worktree.unknown');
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
      return { text: t('view.worktree.created_update'),
        title: t('view.worktree.created_unsupported') };
    }
    const folder = t('view.worktree.folder_time', { time: full(created.folder_at) });
    if (created.state === 'recorded' || created.state === 'estimated') {
      const estimated = created.state === 'estimated';
      const mark = estimated ? '≈ ' : '';
      return {
        text: t('view.worktree.created_label', { time: (estimated ? '≈' : '') + short(created.at) }),
        title: [
          t('view.worktree.recorded_time', { time: mark + full(created.at) }),
          t('view.worktree.age', { age: mark + age(created.at, options) }),
          estimated ? t('view.worktree.estimate_source') : t('view.worktree.record_source'),
          folder
        ].join('\n')
      };
    }
    if (created.state === 'uncertain') {
      return { text: t('view.worktree.created_uncertain'), title: [t('view.worktree.uncertain_time'), t('view.worktree.log_time', { time: full(created.log_at) }),
        t('view.worktree.file_time', { time: full(created.file_at) }), folder].join('\n') };
    }
    return { text: t('view.worktree.created_unknown'), title: [t('view.worktree.unknown_time'), folder].join('\n') };
  }

  function measuredLines(usage, options) {
    const issues = [
      ...COUNTED.filter(([key]) => usage.issues[key] > 0).map(([key, what]) => `${usage.issues[key]} ${what}`),
      ...LIMITS.filter(([key]) => usage.issues[key]).map(([, what]) => what)
    ];
    const heading = usage.metric === 'file_length' ? t('view.worktree.file_sizes') : t('view.worktree.allocated');
    return [
      t('view.worktree.total', { heading, size: bytes(usage.working_bytes) }),
      t('view.worktree.included'),
      usage.admin_bytes === null ? t('view.worktree.unknown_admin') : t('view.worktree.admin', { size: bytes(usage.admin_bytes) }),
      ...(usage.linked_elsewhere_bytes > 0 ? [t('view.worktree.excluded', {
        size: bytes(usage.linked_elsewhere_bytes),
        reason: usage.partial ? t('view.worktree.link_missing') : t('view.worktree.link_external')
      })] : []),
      ...(usage.partial ? [t('view.worktree.partial', { reasons: issues.join(t('view.list_separator')) || t('view.worktree.incomplete') })] : []),
      ...(usage.other_volume > 0 ? [t('view.worktree.skipped', { count: usage.other_volume })] : []),
      ...usage.nested_worktrees.map(nested => t('view.worktree.nested', { path: nested })),
      ...(usage.root_is_link ? [t('view.worktree.root_link')] : []),
      t('view.worktree.shared'),
      t('view.worktree.free_space'),
      t('view.worktree.shared_files'),
      ...(validTime(usage.measured_at)
        ? [t('view.worktree.measured', { age: age(usage.measured_at, options), time: exact(usage.measured_at, options) })] : [])
    ];
  }

  function failureText(failure) {
    if (failure.state === 'not_responding') return t('view.worktree.timeout');
    if (failure.reason === 'invalid_config') return t('view.worktree.invalid_setting', { setting: failure.key || t('view.worktree.invalid_section') });
    return failure.message || UNAVAILABLE[failure.reason] || failure.reason;
  }

  function diskPart(disk, options) {
    const usage = disk.value || disk.previous;
    const noun = usage?.metric === 'file_length' ? t('view.worktree.files') : t('view.worktree.disk');
    const part = (text, ...lines) => ({ text: `${noun} ${text}`, title: lines.join('\n') });
    const previous = usage ? measuredLines(usage, options) : [];
    switch (disk.state) {
      case 'backend_update':
        return { text: t('view.worktree.disk_update'),
          title: t('view.worktree.disk_unsupported') };
      case 'invalid_config':
        return { text: t('view.worktree.disk_setting', { setting: disk.key }),
          title: t('view.worktree.disk_config', { setting: disk.key }) };
      case 'waiting': return part(t('view.worktree.waiting'), t('view.worktree.disk_queued'), ...previous);
      case 'measuring': return part(t('view.worktree.measuring'), t('view.worktree.disk_measuring'), ...previous);
      case 'not_responding': return part(t('view.worktree.stalled'), t('view.worktree.disk_stalled', { reason: failureText(disk) }));
      case 'unavailable':
        if (disk.reason === 'invalid_config' && disk.key) return diskPart({ state: 'invalid_config', key: disk.key }, options);
        return part(t('view.worktree.unavailable'), t('view.worktree.disk_unavailable', { reason: failureText(disk) }));
      case 'measured': {
        const size = bytes(usage.working_bytes);
        const label = usage.partial ? t('view.worktree.size_partial', { size }) : size;
        if (!disk.failure) return part(label, ...previous);
        return part(t('view.worktree.size_failed', { size: label }),
          t('view.worktree.recalc_failed', { reason: failureText(disk.failure) }),
          t('view.worktree.previous'), ...previous);
      }
      default: return part(t('view.worktree.unmeasured'), t('view.worktree.disk_unmeasured'));
    }
  }

  /** `[{ text, title }]` for the segments a row shows. `options` is for tests. */
  function describe(details, options = { locale: language }) {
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
