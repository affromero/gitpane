'use strict';

window.GitpaneActivity = post => {
  const get = id => document.getElementById(id);
  const cards = get('cards'), tasks = get('tasks');
  let frame, expanded, focused;
  const clean = value => String(value ?? '').replace(/[\x00-\x08\x0b-\x1f\x7f\u202a-\u202e\u2066-\u2069]/g, '');
  function send(type, id) {
    post({ type, id, seq: frame?.seq, epoch: frame?.epoch, ownerId: frame?.ownerId });
  }
  function add(parent, tag, name, text) {
    const child = document.createElement(tag);
    child.className = name;
    child.textContent = clean(text);
    parent.appendChild(child);
    return child;
  }
  function button(parent, name, text, title, click) {
    const node = add(parent, 'button', name, text);
    node.title = title;
    node.onclick = click;
    return node;
  }

  function cardRow(card, active) {
    const article = add(cards, 'article', card.focused ? 'focused' : active ? 'dim' : '');
    article.dataset.id = card.handle;
    button(article, 'action', 'Jump', 'Focus terminal (G)', () => send('goto', card.handle));
    const glyph = { working:'◐', blocked:'▲', error:'✕', done:'✓' }[card.state] || '◉';
    const label = [glyph, card.app, card.tag, card.location].filter(Boolean).join(' ');
    const title = button(article, 'title ' + (card.state || ''), label, 'Show progress and output (Enter)', () => {
      expanded = expanded === card.handle ? undefined : card.handle;
      render();
    });
    title.setAttribute('aria-expanded', String(expanded === card.handle));
    if (card.goal) add(article, 'div', '', 'Goal  ' + card.goal);
    if (expanded === card.handle) {
      if (card.diagram.length) add(article, 'div', 'working', card.diagram.join('\n'));
      add(article, 'div', 'muted', card.tail.join('\n') || 'No recent output');
    } else {
      for (const line of card.now) add(article, 'div', 'muted', line);
      if (card.progress) add(article, 'div', 'working', card.progress);
    }
  }

  function taskRow(task) {
    const article = add(tasks, 'article', '');
    article.dataset.id = task.id;
    if (task.readiness !== 'closed' && !frame.taskError) {
      button(article, 'action', task.worktree ? 'Resume' : 'Start', 'Open worktree and launch (w)', () => send('work', task.id));
    }
    const label = [task.glyph, Number.isInteger(task.priority) ? 'P' + task.priority : '', task.id, task.title];
    button(article, 'title ' + task.readiness, label.filter(Boolean).join(' '), 'View task details (Enter)', () => send('detail', task.id));
    const details = [task.readiness.replaceAll('_',' '), task.assignee && '@' + task.assignee,
      task.blocked_by.length && '← ' + task.blocked_by.join(', '), task.worktree && '⎇ ' + task.worktree];
    add(article, 'div', 'muted', details.filter(Boolean).join(' · '));
  }

  function render() {
    const active = document.activeElement;
    const previous = active?.closest('article');
    const feed = previous?.parentElement;
    const scroll = [cards, tasks].map(node => [node.scrollTop, node.scrollLeft]);
    cards.replaceChildren();
    tasks.replaceChildren();
    get('activity-pane').hidden = !frame?.showActivity;
    get('tasks-pane').hidden = !frame?.showTasks;
    if (!frame) return;
    get('filter').textContent = frame.filter;
    get('provider').textContent = clean(frame.provider);
    if (frame.activityError) add(cards, 'div', 'error', frame.activityError);
    if (frame.taskError) add(tasks, 'div', 'error', frame.taskError);
    const focus = frame.cards.find(card => card.focused)?.handle;
    for (const card of frame.cards) cardRow(card, focus);
    if (frame.omitted) add(cards, 'div', 'muted', frame.omitted + ' more panes');
    if (!frame.cards.length && !frame.activityError) add(cards, 'div', 'muted', 'No live agents');
    for (const task of frame.tasks) taskRow(task);
    if (!frame.tasks.length && !frame.taskError) add(tasks, 'div', 'muted', frame.provider ? 'No matching tasks' : 'No task store');
    if (feed) {
      const row = [...feed.children].find(el => el.dataset.id === previous.dataset.id);
      row?.querySelector(active.classList.contains('action') ? '.action' : '.title')?.focus({ preventScroll:true });
    }
    [cards, tasks].forEach((node, index) => {
      [node.scrollTop, node.scrollLeft] = scroll[index];
    });
    if (focus && focus !== focused) cards.querySelector('.focused')?.scrollIntoView({ block:'nearest', inline:'nearest' });
    focused = focus;
  }

  for (const id of ['filter','refresh','attention']) get(id).onclick = () => send(id);
  document.addEventListener('keydown', event => {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    const row = event.target.closest('article');
    const feed = event.target.closest('.feed');
    switch (event.key) {
      case 'A': send('attention'); break;
      case 'T': send('toggle'); break;
      case 'c': if (!get('tasks-pane').hidden) send('filter'); break;
      case 'G': if (feed === cards && row) send('goto', row.dataset.id); break;
      case 'w': if (feed === tasks) row?.querySelector('.action')?.click(); break;
      case 'ArrowRight': case 'l':
        if (!feed) return;
        feed.scrollLeft += 48;
        break;
      case 'ArrowLeft': case 'h':
        if (!feed) return;
        feed.scrollLeft = Math.max(0, feed.scrollLeft - 48);
        break;
      case 'ArrowDown': case 'j': case 'ArrowUp': case 'k': {
        if (!feed) return;
        const down = event.key === 'j' || event.key === 'ArrowDown';
        const next = row ? down ? row.nextElementSibling : row.previousElementSibling : feed;
        next?.querySelector('.title')?.focus();
        break;
      }
      default: return;
    }
    event.preventDefault();
  });

  return message => {
    if (message.type !== 'snapshot' && message.type !== 'clear') return;
    if (message.epoch !== frame?.epoch || message.type === 'clear') {
      expanded = focused = undefined;
      cards.scrollTop = tasks.scrollTop = cards.scrollLeft = tasks.scrollLeft = 0;
    }
    frame = message.type === 'snapshot' ? message : undefined;
    render();
  };
};
