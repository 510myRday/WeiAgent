import assert from 'node:assert/strict';
import { chromium } from 'playwright-core';
import { preview } from 'vite';

const pages = ['chat', 'groups', 'agents', 'settings', 'tools', 'skills', 'monitor', 'tasks', 'memos', 'scheduling'];
const widths = [1440, 1024, 921, 768, 390, 320];
const time = '2026-11-15T02:00:00Z';
const agent = {
  id: 'a', name: '测试智能体 Example with a long title', description: 'Example agent',
  model_provider_id: '', model_id: '', avatar_icon: 'bot', avatar_color: '#22c55e',
  created_at: time, updated_at: time,
};
const skills = {
  skills_dir: 'skills', defaults: [], overrides: {}, effective: [], groups: [],
  orphan_skills: [], orphan_groups: [], diagnostics: [], conflicts: [],
};
const tools = {
  max_llm_iterations: 99,
  terminal: { enabled: true, permission_mode: 'request_approval', approval_grants: [], default_timeout_ms: 30000, allowed_cwd_roots: [] },
  web_search: { enabled: false, sources: [], extraction: {}, key_selection: 'sequential' },
  evidence_storage: { enabled: true, retention_days: 30, max_total_mb: 200 },
  task_planning: { enabled: true, progress_interval: 5 },
  image_generation: { enabled: false },
  coding_agent: { enabled: false, runtime_mode: 'approval-required', timeout_seconds: 900 },
};
const messages = Array.from({ length: 80 }, (_, index) => ({
  id: String(index), role: 'assistant', agent_id: 'a', conversation_id: 'example', status: 'done',
  content: '欢迎回来 **Hello** ' + index, created_at: time,
}));

function fixtures(language) {
  return new Map(Object.entries({
    '/api/settings': {
      host: '127.0.0.1', port: 18001, log_level: 'info', avatar_icon: 'bot', avatar_color: '#22c55e',
      language, request_timeout_seconds: 60, request_retry_attempts: 5,
      context_compress_threshold_percent: 85, goal_loop_iterations: 10000, llm_log_enabled: false,
    },
    '/api/agents': [agent],
    '/api/tools/defaults': tools,
    '/api/tools/environment-runtime': { supported: true, available: true, components: [] },
    '/api/agents/a/workspace': { personality: '', memory: '', instructions: '' },
    '/api/agents/a/tools-config': { defaults: tools, effective: tools, overrides: { terminal: { approval_grants: [] } } },
    '/api/agents/a/skills-config': skills,
    '/api/agents/a/mcp-config': { defaults: [], overrides: {}, effective: [] },
    '/api/skills': skills,
    '/api/skills/changes': { events: [], revision: 0 },
    '/api/llm-logs': { items: [], total: 0 },
    '/api/tasks/summary': { automatic: 0, total: 0, today: 0, added_today: 0 },
    '/api/quick-notes/groups': { groups: [], ungrouped: 0 },
    '/api/quick-notes': [],
    '/api/conversations/revisions': { a: '1' },
    '/api/agents/a/conversations': [{
      id: 'example', agent_id: 'a', title: '示例会话', message_count: messages.length,
      is_pinned: false, created_at: time, updated_at: time,
    }],
    '/api/conversations/example/messages/page': { messages, has_more: false },
    '/api/conversations/example/run': null,
  }));
}

async function mockPage(browser, url, width, data, onWrite) {
  const language = data.get('/api/settings').language;
  const mobile = width <= 920;
  const page = await browser.newPage({ viewport: { width, height: 900 }, hasTouch: mobile });
  page.setDefaultTimeout(8000);
  const errors = [];
  const requests = [];
  page.on('pageerror', (error) => errors.push(error.message));
  page.on('console', (message) => { if (message.type() === 'error') errors.push(message.text()); });
  await page.addInitScript((language) => localStorage.setItem('weiagent-locale', language), language);
  await page.route('**/*', (route) => {
    const request = route.request();
    const { origin, pathname } = new URL(request.url());
    if (origin !== url.origin) return route.abort();
    if (!pathname.startsWith('/api/')) return route.continue();
    requests.push(pathname);
    if (request.method() !== 'GET') {
      const result = onWrite?.(request.method(), pathname, request.postDataJSON());
      if (result === undefined) errors.push(`Unexpected write to ${pathname}`);
      return route.fulfill({ json: result ?? {} });
    }
    return route.fulfill({ json: data.has(pathname) ? data.get(pathname) : [] });
  });

  return { page, errors, requests };
}

async function checkWorkspaceUnread(browser, url) {
  const data = fixtures('zh');
  const revisions = data.get('/api/conversations/revisions');
  const chat = data.get('/api/agents/a/conversations')[0];
  const topic = { ...chat, id: 'topic', message_count: 1 };
  revisions['group:team'] = '1';
  data.set('/api/groups', [{ id: 'team', name: '测试群', coordinator_agent_id: 'a', member_ids: [], created_at: time, updated_at: time }]);
  data.set('/api/groups/team/conversations', [topic]);
  const { page, requests, errors } = await mockPage(browser, url, 1280, data);
  try {
    await page.goto(url + '#page=tasks&agent=a&view=main', { waitUntil: 'networkidle' });
    const nav = page.locator('.sidebar-nav');
    const direct = nav.getByRole('button', { name: '单聊', exact: true });
    const groups = nav.getByRole('button', { name: '群聊', exact: true });
    const directBadge = direct.locator('.unread-count-badge');
    const groupBadge = groups.locator('.unread-count-badge');
    assert.equal(await nav.locator('.unread-count-badge').count(), 0);
    chat.message_count++;
    topic.message_count++;
    revisions.a = revisions['group:team'] = '2';
    await directBadge.filter({ hasText: /^1$/ }).waitFor();
    await groupBadge.filter({ hasText: /^1$/ }).waitFor();
    assert(!requests.some(path => path.endsWith('/messages/page')), 'Unread checks should not load transcripts');
    await direct.click();
    await page.locator('.chat-area').waitFor();
    await directBadge.waitFor({ state: 'detached' });
    assert.equal(await groupBadge.textContent(), '1');
    await nav.getByRole('button', { name: '备忘录', exact: true }).click();
    await page.locator('.chat-area').waitFor({ state: 'hidden' });
    const reply = { ...messages.at(-1), id: 'reply', content: '后台回复已到达' };
    data.set('/api/conversations/example/messages/page', { messages: [...messages, reply], has_more: false });
    chat.message_count++;
    revisions.a = '3';
    await directBadge.filter({ hasText: /^1$/ }).waitFor();
    await groupBadge.filter({ hasText: /^1$/ }).waitFor();
    await direct.click();
    await page.getByText(reply.content, { exact: true }).waitFor();
    await directBadge.waitFor({ state: 'detached' });
    assert.equal(await groupBadge.textContent(), '1');
    await groups.click();
    await page.locator('.chat-list-pane').getByRole('heading', { name: '群聊', exact: true }).waitFor();
    assert.equal(await groups.getAttribute('aria-current'), 'page');
    assert.equal(await direct.getAttribute('aria-current'), null);
    assert.equal(await groupBadge.textContent(), '1');
    assert.deepEqual(errors, []);
    console.log('Workspace unread badges passed');
  } finally {
    await page.close();
  }
}

async function checkMemoMarkdown(browser, url) {
  const data = fixtures('zh');
  const link = 'https://example.com/products/' + 'campus'.repeat(30);
  const content = '1. ' + link + ' 学校解决方案\n2. [查看报告](https://example.org/report) **重点**';
  const note = { id: 'sample', title: '调研记录', group_id: null, version: 1, content, created_at: time, updated_at: time };
  data.set('/api/quick-notes', [note]);
  data.set('/api/quick-notes/sample', note);
  const { page, errors } = await mockPage(browser, url, 1280, data);
  try {
    await page.context().route('https://example.org/report', (route) => route.fulfill({ body: 'Report', contentType: 'text/plain' }));
    await page.goto(url + '#page=tasks&tab=notes&view=main');
    await page.waitForURL(/page=memos/);
    for (const width of [1280, 390, 320]) {
      await page.setViewportSize({ width, height: 800 });
      await page.locator('.quick-note-card').click();
      const dialog = page.getByRole('dialog');
      const links = dialog.locator('article ol a');
      await links.first().waitFor();
      assert.equal(await links.first().getAttribute('href'), link);
      assert.equal(await links.last().getAttribute('target'), '_blank');
      // Measure layout independently of the dialog's opening transform.
      const readerWidth = await dialog.evaluate((node) => node.offsetWidth);
      assert(readerWidth >= Math.min(width, 1000) && readerWidth <= width);
      if (width === 1280) {
        const [report] = await Promise.all([page.waitForEvent('popup'), links.last().click()]);
        await report.waitForURL('https://example.org/report');
        await report.close();
      }
      assert(await dialog.locator('article').evaluate((node) => node.scrollWidth <= node.clientWidth + 1));
      await dialog.getByRole('button', { name: '编辑', exact: true }).click();
      const editor = dialog.locator('textarea');
      assert.equal(await editor.inputValue(), content);
      assert.equal(await dialog.evaluate((node) => node.offsetWidth), readerWidth);
      assert((await editor.boundingBox()).height > 320);
      await page.keyboard.press('Escape');
      await dialog.waitFor({ state: 'hidden' });
    }
    assert.deepEqual(errors, []);
    console.log('Memo Markdown, long links and editor sizing passed');
  } finally {
    await page.close();
  }
}

async function checkMemoGroupSort(browser, url) {
  const data = fixtures('en');
  const groups = ['Work', 'Ideas', 'Reading'].map((name, i) => ({ name, id: String(i), count: i }));
  const root = '/api/quick-notes/groups';
  data.set(root, { groups, ungrouped: 0 });
  const writes = [];
  const { page, errors } = await mockPage(browser, url, 1280, data, (method, path, body) => {
    if (method !== 'PUT' || path !== root + '/order') return;
    writes.push(body.ids);
    data.set(root, { groups: body.ids.map(id => groups[Number(id)]), ungrouped: 0 });
    return {};
  });
  try {
    await page.goto(url + '#page=memos&view=main');
    const filters = page.locator('.memo-filters');
    const work = filters.getByRole('button', { name: 'Work' });
    const reading = filters.getByRole('button', { name: 'Reading' });
    await work.click();
    await reading.dragTo(work, { sourcePosition: { x: 40, y: 16 }, targetPosition: { x: 40, y: 16 } });
    await filters.locator('.memo-sortable').first().getByText('Reading').waitFor();
    assert.equal(await work.getAttribute('aria-pressed'), 'true');
    assert.deepEqual(await filters.locator('.memo-name').allTextContents(),
      ['All memos', 'Ungrouped', 'Reading', 'Work', 'Ideas']);
    await page.reload();
    await filters.locator('.memo-sortable').first().getByText('Reading').waitFor();
    assert.deepEqual(writes, [['2', '0', '1']]);
    assert.deepEqual(errors, []);
    console.log('Memo drag sorting, selection and reload passed');
  } finally {
    await page.close();
  }
}

async function checkGroupAvatars(browser, url) {
  const data = fixtures('zh');
  const agents = Array.from({ length: 7 }, (_, i) => ({ ...agent, id: 'agent-' + i }));
  const sizes = [1, 2, 3, 4, 7];
  data.set('/api/agents', agents);
  data.set('/api/groups', sizes.map((size) => ({
    id: 'group-' + size, name: 'Team ' + size, coordinator_agent_id: agents[0].id,
    member_ids: agents.slice(1, size).map((member) => member.id), created_at: time, updated_at: time,
  })));
  const { page, errors } = await mockPage(browser, url, 390, data);
  try {
    await page.goto(url + '#page=groups&view=list', { waitUntil: 'networkidle' });
    const mosaics = await page.locator('.chat-list-pane .group-avatar:visible').evaluateAll((nodes) => nodes.map((node) => {
      const grid = node.querySelector('.group-avatar-mosaic').getBoundingClientRect();
      const tiles = Array.from(node.querySelectorAll('.group-avatar-tile'), (tile) => {
        const rect = tile.getBoundingClientRect();
        return [rect.x - grid.x, rect.y - grid.y, rect.width, rect.height];
      });
      return { count: Number(node.querySelector('small')?.textContent), width: grid.width, tiles };
    }));
    assert.deepEqual(mosaics.map((m) => m.count).sort((a, b) => a - b), sizes);
    const side = mosaics.find((m) => m.count === 4).tiles[0][2];
    for (const { count, width, tiles } of mosaics) {
      const end = width - side;
      const center = end / 2;
      const positions = count === 1 ? [[center, center]]
        : count === 2 ? [[0, center], [end, center]]
        : count === 3 ? [[center, 0], [0, end], [end, end]]
        : [[0, 0], [end, 0], [0, end], [end, end]];
      assert.deepEqual(tiles, positions.map(([x, y]) => [x, y, side, side]), 'Group avatar for ' + count);
    }
    await page.getByRole('button', { name: '创建群聊', exact: true }).click();
    const dialog = page.getByRole('dialog');
    await dialog.getByRole('button', { name: '选择主智能体' }).click();
    const leads = dialog.getByRole('radiogroup', { name: '选择主智能体' });
    await leads.waitFor();
    assert.equal(await leads.getByRole('radio').count(), agents.length);
    assert.equal(await leads.locator('.avatar-artwork').count(), agents.length);
    await leads.locator('strong').first().click();
    await page.keyboard.press('ArrowDown');
    assert(await leads.getByRole('radio').nth(1).isChecked(), 'Keyboard changes the lead');
    await dialog.getByRole('button', { name: '确认' }).click();
    await dialog.getByRole('button', { name: '选择子智能体' }).click();
    assert.equal(await dialog.getByRole('checkbox').count(), agents.length - 1);
    assert.equal(await dialog.locator('input[type=checkbox][value=agent-1]').count(), 0);
    await dialog.getByRole('checkbox').first().check();
    await dialog.getByRole('button', { name: '确认' }).click();
    assert.equal(await dialog.locator('.group-member-row .avatar-artwork').count(), 2);
    assert.equal(await dialog.getByRole('checkbox').count(), 0);
    assert(await dialog.locator('.group-editor').evaluate((node) => node.scrollWidth <= node.clientWidth + 1));
    assert.deepEqual(errors, []);
    console.log('Group avatars, lead selection and member layout passed');
  } finally {
    await page.close();
  }
}

async function checkViewport(browser, url, width) {
  const mobile = width <= 920;
  const language = width === 1440 || width === 768 ? 'zh' : 'en';
  const data = fixtures(language);
  const skillRows = [
    { name: 'weiagentcli', description: 'Built in', is_builtin: true, group_id: 'builtin', skill_md: '/local/skills/weiagentcli/SKILL.md' },
    { name: 'design', description: 'Design skill for websites and applications', skill_md: '/local/skills/前端 设计/SKILL.md', source_url: 'https://example.invalid/design' },
  ];
  data.set('/api/skills', { ...skills, defaults: skillRows, groups: [{ id: 'builtin', is_builtin: true }] });
  data.set('/api/skills/weiagentcli/content', {
    path: 'SKILL.md', cwd: '/local/skills/weiagentcli', content: '# CLI', media_type: 'text/markdown', updated_at: time,
    files: [], scripts: [], references: [], examples: [],
  });
  data.set('/api/quick-notes/groups', { groups: [{ id: 'design', name: 'Design', count: 4 }], ungrouped: 2 });
  Object.assign(data.get('/api/tasks/summary'), {
    quick_notes: 6, total: 40, manual: 23, manual_with_runs: 20, manual_without_runs: 3,
    scheduled: 17, automatic: 12, paused: 5, ended: 0,
  });
  if (width === 1440) {
    data.set('/api/conversations/example/task-plans', [{
      conversation_id: 'example', planning_id: 'plan', conversation_message_id: null, active: true,
      plan: [{ step: 'Review', status: 'completed' }], created_at: time, updated_at: time,
    }]);
    const last = messages.at(-1);
    data.get('/api/conversations/example/messages/page').messages = [
      ...messages.slice(0, -1),
      { ...last, content: last.content + '\n\n```js\nconst value = "hello";\n```' },
    ];
    data.set('/api/agents', [{ ...agent, model_provider_id: 'local', model_id: 'demo' }]);
    data.set('/api/model-providers', [{
      id: 'local', name: 'Example', provider_type: 'openai_compatible',
      models: ['demo'], model_configs: [], base_url: 'https://example.invalid',
    }]);
  }
  const { page, errors, requests } = await mockPage(browser, url, width, data);
  try {
    for (const nav of pages) {
      requests.length = 0;
      const label = `${nav} at ${width}px`;
      // Force a fresh document so styles left by another view cannot mask a missing import.
      await page.goto(`${url}?smoke=${nav}#page=${nav}&agent=a&view=main`, { waitUntil: 'networkidle' });
      await page.evaluate(() => globalThis.document.fonts.ready);
      assert.deepEqual(errors, [], label);
      assert.equal(new URLSearchParams(new URL(page.url()).hash.slice(1)).get('page'), nav === 'scheduling' ? 'tasks' : nav, label);
      if (nav !== 'chat' && nav !== 'groups') {
        assert(!requests.some((path) => path.endsWith('/messages/page')), `Unexpected chat history in ${label}`);
      }
      assert.equal(await page.locator('.error-boundary-fallback, .panel-loading, .page-recovery[role="alert"]').count(), 0, label);
      const panes = page.locator('.main-pane:visible, .context-pane:visible');
      assert(await panes.count() > 0, label);
      if (mobile) assert.equal(await panes.count(), 1, `${label} must show one pane`);
      const visibleLayout = page.locator([
        '.main-pane', '.context-pane', '.rail-nav-label', '.agent-config-tabs', '.task-categories',
        '.sidebar-nav', '.composer-box', '.chat-main-header',
      ].map((selector) => `${selector}:visible`).join(', '));
      const overflow = await visibleLayout.evaluateAll((nodes) => nodes.filter((node) => node.scrollWidth > node.clientWidth + 2).map((node) => node.className));
      assert.deepEqual(overflow, [], label);
      const wrongTitles = await page.locator('.config-page-header h2:visible').evaluateAll((headings) =>
        headings.filter((heading) => {
          const style = globalThis.getComputedStyle(heading);
          return style.fontSize !== style.getPropertyValue('--font-size-page-title').trim();
        }).map((heading) => heading.textContent));
      assert.deepEqual(wrongTitles, [], `${label} page title scale`);
      if (mobile) {
        const small = await page.locator('.button:visible, .icon-button:visible').evaluateAll((buttons) =>
          buttons.filter((button) => button.offsetHeight < 44).map((button) => button.className));
        assert.deepEqual(small, [], `${label} touch target height`);
      }
      if (nav === 'skills' && !mobile) {
        await page.evaluate(() => Object.defineProperty(navigator, 'clipboard', {
          value: { writeText: async (text) => { globalThis.copiedPath = text; } },
        }));
        for (const skill of skillRows) {
          const actions = page.locator('.skills-list-item-row').filter({ hasText: skill.name }).locator('.skills-list-item-actions');
          const move = await actions.getByRole('button').first().boundingBox();
          const copy = actions.getByRole('button', { name: /SKILL\.md/ });
          const box = await copy.boundingBox();
          assert(box.x === move.x && box.y >= move.y + move.height, label);
          await copy.click();
          assert.equal(await page.evaluate(() => globalThis.copiedPath), skill.skill_md, label);
          await page.getByText(language === 'zh' ? 'skill本地路径已复制' : 'Local skill path copied', { exact: true }).first().waitFor();
        }
        assert.equal(await page.locator('.skills-list-item.is-active strong').innerText(), 'weiagentcli', label);
        assert.equal(await page.getByRole('dialog').count(), 0, label);
      }
      if (nav === 'skills') {
        if (mobile) await page.goto(`${url}#page=skills&agent=a&view=list`, { waitUntil: 'networkidle' });
        const row = page.locator('.skills-list-item-row').filter({ hasText: 'design' });
        const select = row.locator('.skills-select-button');
        await select.click();
        assert.equal(await select.getAttribute('aria-pressed'), 'true', label);
        const checkbox = await select.boundingBox();
        const icon = await row.locator('.list-item-leading').boundingBox();
        assert(checkbox.x + checkbox.width <= icon.x, `${label} selection overlaps skill icon`);
        const toolbar = page.locator('.skills-selection-toolbar');
        assert(await toolbar.evaluate((bar) => {
          const count = bar.querySelector('[role="status"]');
          const move = bar.querySelector('.button > span');
          return bar.scrollWidth <= bar.clientWidth && [count, move].every((node) =>
            node.scrollWidth <= node.clientWidth && node.offsetHeight <= parseFloat(globalThis.getComputedStyle(node).lineHeight) + 1);
        }), `${label} selection count and action must fit on one line`);
        const moveButton = toolbar.locator('[aria-haspopup="menu"]');
        await moveButton.click();
        const menu = await toolbar.getByRole('menu').boundingBox();
        const trigger = await moveButton.boundingBox();
        assert(menu.y >= trigger.y + trigger.height, `${label} move menu opens below the toolbar action`);
        await page.keyboard.press('Escape');
        await toolbar.locator('.icon-button').click();
        assert.equal(await toolbar.count(), 0, label);
      }
      if (nav === 'tasks' || nav === 'memos' || nav === 'scheduling') {
        const categories = page.locator('.task-categories');
        assert.equal(await page.locator('.main-pane .task-categories, .main-pane .search-input').count(), 0, label);
        assert.equal(await page.locator('.task-filter-pane .search-input').count(), 1, label);
        const selected = nav === 'memos' ? 'notes' : nav === 'scheduling' ? 'scheduled' : 'manual';
        assert.deepEqual(await categories.locator('.task-category').evaluateAll(nodes => nodes.map(node => node.id)),
          nav === 'memos' ? ['task-category-notes'] : ['task-category-manual', 'task-category-scheduled'], label);
        assert.equal(await categories.locator('#task-filters-' + selected + ' button').first().getAttribute('aria-pressed'), 'true', label);
        assert.equal(await categories.locator('[aria-expanded=true]').getAttribute('id'), 'task-category-' + selected, label);
        assert.deepEqual(await categories.locator('.task-category .task-category-count').allTextContents(),
          selected === 'notes' ? [] : selected === 'manual' ? ['17'] : ['23'], label);
        assert.deepEqual(await categories.locator('.task-subfilters:not([hidden]) .task-category-count').allTextContents(),
          selected === 'notes' ? ['6', '2', '4'] : selected === 'manual' ? ['23', '20', '3'] : ['17', '12', '5', '0'], label);
        if (nav !== 'memos') {
          assert(!requests.some(path => path.startsWith('/api/quick-notes')), label);
          if (mobile) await page.locator('.task-filter-button').click();
          const next = selected === 'manual' ? 'scheduled' : 'manual';
          await categories.locator('#task-category-' + next).click();
          await categories.locator('#task-filters-' + next + ' button').first().click();
          await page.locator('.tasks-workspace .task-create').waitFor();
          assert.equal(await categories.locator('[aria-expanded=true]').getAttribute('id'), 'task-category-' + next, label);
        }
        if (nav === 'memos') {
          if (mobile) await page.locator('.task-filter-button').click();
          const search = page.locator('.task-filter-pane .search-input input');
          await search.fill('report');
          const positions = await categories.locator('.task-category').evaluateAll((buttons) => buttons.map((button) => button.getBoundingClientRect().top));
          assert(positions.every((y, i) => !i || y > positions[i - 1]), label);
          await search.press('Enter');
          const switcher = page.locator('.quick-notes .pane-actions .memo-views');
          await switcher.waitFor();
          const create = await page.locator('.quick-notes .task-create').last().boundingBox();
          const views = await switcher.boundingBox();
          assert(views.x >= create.x + create.width && Math.abs(views.y + views.height / 2 - create.y - create.height / 2) < 1, label);
          if (mobile) {
            await page.locator('.task-active-search').click();
            await page.locator('.task-filter-button').click();
          } else {
            await search.press('Escape');
          }
          assert.equal(await search.inputValue(), '', label);
          await categories.locator('#task-filters-notes button').first().click();
          assert.equal(await page.locator('.quick-notes .task-create').count(), 2, label);
          const emptyNotes = page.locator('.quick-notes .empty-state');
          await emptyNotes.waitFor();
          const centered = await emptyNotes.evaluate((node) => {
            const pane = node.closest('.main-pane');
            const bounds = pane.getBoundingClientRect();
            const icon = node.querySelector('.empty-state-icon').getBoundingClientRect();
            const group = node.getBoundingClientRect();
            return Math.abs(icon.x + icon.width / 2 - bounds.x - pane.clientWidth / 2) < 1
              && Math.abs(group.y + group.height / 2 - bounds.y - pane.clientHeight / 2) < 1;
          });
          assert(centered, 'Quick notes empty state should be centered in the main pane ' + label);
          assert.equal(await categories.locator('[aria-expanded=true]').count(), 1, label);
          assert.equal(await page.locator('.task-composer, .task-complete-button').count(), 0, label);
          assert(!requests.includes('/api/tasks/settings'), label);
        }
      }
      if (nav === 'chat') {
        if (!mobile) {
          const rail = page.locator('.sidebar-nav');
          const monitor = await rail.locator('.desktop-nav-item').nth(3).boundingBox();
          const settings = await rail.locator('.desktop-nav-item').nth(4).boundingBox();
          assert(monitor && settings && Math.abs(settings.y - monitor.y - monitor.height) < 8, label);
          await page.locator('.rail-search').click();
          const jump = page.locator('.jump-list button');
          await jump.first().waitFor();
          assert.deepEqual(await jump.allTextContents(), await rail.locator('button:not(.mobile-more-button)').evaluateAll(
            buttons => buttons.map(button => button.getAttribute('aria-label'))
          ), label);
          await page.keyboard.press('Escape');
          await jump.first().waitFor({ state: 'hidden' });
        }
        const rows = await page.locator('.message-list-virtual-row').count();
        assert(rows > 0 && rows < messages.length, 'Long chats should be virtualized');
        await page.getByText('Hello', { exact: true }).last().waitFor();
        if (width === 1440) {
          await checkCodeTheme(page);
          await checkPlanBackground(page);
          await page.getByRole('button', { name: '切换到浅色外观' }).click();
          await checkCodeTheme(page);
          await checkPlanBackground(page);
          await page.getByRole('button', { name: '切换到深色外观' }).click();
          const filter = page.locator('.chat-list-pane .search-input input');
          await page.locator('.rail-header .rail-avatar-button').click();
          const picker = page.locator('.rail-header .avatar-popover-panel');
          await picker.waitFor();
          const bounds = await picker.boundingBox();
          assert(bounds && bounds.y >= 0 && bounds.y + bounds.height <= 900, 'Avatar picker must fit below the header');
          await page.keyboard.press('Escape');
          await picker.waitFor({ state: 'hidden' });
          await page.locator('.sidebar-footer .icon-button[aria-expanded]:last-child').click();
          await filter.waitFor({ state: 'hidden' });
          await page.keyboard.press('Control+k');
          await page.locator('.chat-list-pane input:focus').waitFor();
          assert(await page.locator('.chat-list-pane .search-input').evaluate((field) =>
            globalThis.getComputedStyle(field).boxShadow !== 'none'), 'Search shows its focus ring');
          await filter.fill('找不到的标题');
          await page.locator('.chat-list-pane .search-input button').click();
          assert.equal(await filter.inputValue(), '');
          assert(await filter.evaluate((node) => node.matches(':focus')));
          const draft = '未发送的草稿';
          const editor = page.locator('.chat-area textarea');
          await editor.fill(draft);
          const navBar = page.locator('.sidebar-nav');
          await navBar.getByRole('button', { name: '任务', exact: true }).click();
          await page.locator('.tasks-main').waitFor();
          await navBar.getByRole('button', { name: '单聊', exact: true }).click();
          await editor.waitFor();
          assert.equal(await editor.inputValue(), draft, 'Navigation must preserve the composer');
          assert.equal(requests.filter((path) => path.endsWith('/messages/page')).length, 1, 'Navigation reloaded chat history');
        }
        if (mobile) {
          const more = page.locator('.mobile-more-button');
          const box = await more.boundingBox();
          assert(box && box.y + box.height <= 900, 'More button must fit the navigation bar');
          await more.click();
          const dialog = page.getByRole('dialog');
          await dialog.waitFor();
          assert(await dialog.evaluate((node) => node.scrollWidth <= node.clientWidth + 1), 'Mobile menu fits');
          await page.keyboard.press('Escape');
          await page.getByRole('dialog').waitFor({ state: 'hidden' });
          assert(await more.evaluate((node) => node.matches(':focus')), 'Return focus to the More button');
        }
      }
    }
    assert.deepEqual(errors, [], `Errors at ${width}px`);
    console.log(`Chrome ${width}px (${language}) passed ${pages.length} views`);
  } finally {
    await page.close();
  }
}

async function checkSubscriptionPlan(browser, url, width) {
  const data = fixtures('zh');
  data.set('/api/agents', [{ ...agent, model_provider_id: 'sub', model_id: 'demo' }]);
  data.set('/api/model-providers', [{
    id: 'sub', name: 'Demo', provider_type: 'chatgpt_subscription', models: ['demo'], model_configs: [],
  }]);
  const { page, errors } = await mockPage(browser, url, width, data);
  try {
    await page.goto(`${url}#page=chat&agent=a&view=main`, { waitUntil: 'networkidle' });
    const summary = page.locator('.task-plan-panel__summary');
    await summary.click();
    await page.getByText('当前会话暂无任务规划').waitFor();
    data.set('/api/conversations/example/task-plans', [{
      conversation_id: 'example', planning_id: 'plan-1', conversation_message_id: null, active: true,
      plan: [{ step: '检查计划进度', status: 'in_progress' }], created_at: time, updated_at: time,
    }]);
    await page.reload({ waitUntil: 'networkidle' });
    await summary.click();
    await page.getByText('检查计划进度').waitFor();
    const usage = await page.locator('.chatgpt-usage').boundingBox();
    const plan = await page.locator('.task-plan-panel').boundingBox();
    const composer = await page.locator('.composer-box').boundingBox();
    assert(usage && plan && composer && usage.y + usage.height <= plan.y && plan.y + plan.height <= composer.y + 1,
      'Subscription usage should sit above the task plan and composer at ' + width + 'px');
    assert.deepEqual(errors, []);
  } finally {
    await page.close();
  }
}

async function checkPlanBackground(page) {
  const summary = page.locator('.task-plan-panel__summary');
  await summary.waitFor();
  for (const expanded of [false, true]) {
    assert.equal(await summary.getAttribute('aria-expanded'), String(expanded));
    const backgrounds = await page.locator('.chat-area').evaluate((chat) =>
      ['.messages', '.chat-composer-stack', '.composer'].map((selector) =>
        globalThis.getComputedStyle(chat.querySelector(selector)).backgroundColor));
    assert.equal(new Set(backgrounds).size, 1, 'Task plan margins must match the chat background');
    await summary.click();
  }
}

async function checkCodeTheme(page) {
  const code = page.locator('.code-block-wrap');
  await code.locator('.hljs-keyword').waitFor();
  const mismatches = await code.evaluate((block) => {
    const style = globalThis.getComputedStyle;
    const probe = globalThis.document.createElement('span');
    const checks = [
      ['pre', 'backgroundColor', '--surface-code'],
      ['code', 'color', '--text-code'],
      ['.code-language-label', 'color', '--text-code'],
      ['.hljs-keyword', 'color', '--syntax-keyword'],
      ['.hljs-string', 'color', '--syntax-string'],
    ];
    return checks.filter(([selector, property, token]) => {
      probe.style.color = style(block).getPropertyValue(token).trim();
      return style(block.querySelector(selector))[property] !== probe.style.color;
    });
  });
  assert.deepEqual(mismatches, [], 'Rendered code must follow the current theme');
}

// CSS tokens are opaque sRGB colors. Check the pairs used by labels, inputs and actions.
async function checkThemeContrast(page) {
  const failures = await page.evaluate(() => {
    const style = globalThis.getComputedStyle(globalThis.document.documentElement);
    const luminance = (name) => {
      const hex = style.getPropertyValue('--' + name).trim();
      if (!/^#[a-f0-9]{6}$/i.test(hex)) throw new Error('Expected opaque hex for ' + name);
      const [r, g, b] = hex.slice(1).match(/../g).map((channel) => {
        const value = parseInt(channel, 16) / 255;
        return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * r + 0.7152 * g + 0.0722 * b;
    };
    const pairs = [
      ['rail-text', 'surface-rail'], ['rail-dim', 'surface-rail'], ['rail-highlight', 'rail-active'],
      ['color-on-primary', 'color-primary'], ['text-terminal', 'surface-terminal'],
      ['text-terminal-error', 'surface-terminal-error'],
      ...['text-code', 'syntax-keyword', 'syntax-title', 'syntax-value', 'syntax-string', 'syntax-builtin',
        'color-muted', 'color-success'].map((color) => [color, 'surface-code']),
      ...['success', 'warning', 'danger', 'info'].map((tone) => ['color-' + tone, 'color-' + tone + '-soft']),
      ...['main', 'subtle', 'pane', 'input', 'context', 'active', 'message-user'].flatMap((surface) =>
        ['text', 'text-soft', 'muted', 'placeholder', 'primary-deep'].map((color) => ['color-' + color, 'surface-' + surface])),
    ];
    return pairs.filter(([fg, bg]) => {
      const a = luminance(fg);
      const b = luminance(bg);
      return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05) < 4.5;
    });
  });
  assert.deepEqual(failures, [], 'Insufficient text contrast');
}

async function checkSubpages(browser, url) {
  const data = fixtures('zh');
  const { page, errors } = await mockPage(browser, url, 390, data);
  const open = (query) => page.goto(`${url}?${query}#page=${query}&agent=a`, { waitUntil: 'networkidle' });
  async function checkTable(selector) {
    const table = page.locator(selector);
    await table.locator('tbody button').first().waitFor();
    assert(await table.evaluate((node) => {
      const bounds = node.getBoundingClientRect();
      return node.scrollWidth <= node.clientWidth + 1 && [...node.querySelectorAll('tbody button')].every((button) => {
        const rect = button.getBoundingClientRect();
        return rect.width > 0 && rect.left >= bounds.left && rect.right <= bounds.right;
      });
    }), `Row actions must fit without horizontal scrolling in ${selector}`);
  }

  try {
    await open('settings&section=runtime&view=main');
    assert.equal(await page.locator('.runtime-address code').textContent(), 'http://127.0.0.1:18001');
    await checkThemeContrast(page);
    await page.locator('.mobile-more-button').click();
    await page.getByRole('button', { name: '切换到浅色外观' }).click();
    await page.reload();
    await page.locator('html[data-theme="light"] #settings-port').fill('');
    await page.locator('#settings-port-error').waitFor();
    await checkThemeContrast(page);
    assert.equal(await page.locator('.runtime-address button').count(), 0);
    await page.locator('#settings-port').fill('18001');

    await open('settings&section=proxies&view=main');
    await page.getByRole('button', { name: '添加第一个代理' }).waitFor();
    data.set('/api/ip-proxies', [{
      id: 'proxy', name: '研发网络', url: 'http://127.0.0.1:7890', protocol: 'http',
      enabled: true, is_pinned: false, status: 'unchecked', created_at: time, updated_at: time,
    }]);
    await page.reload();
    await checkTable('.ip-proxy-table-wrap');
    await page.getByRole('button', { name: '编辑代理' }).click();
    assert.equal(await page.locator('#ip-proxy-name').inputValue(), '研发网络');
    await page.keyboard.press('Escape');

    const log = {
      id: 'sample', agent_id: 'a', agent_name: agent.name, provider_name: 'Example',
      model_id: 'demo', raw_status: 200, has_payload: true, created_at: time,
    };
    data.set('/api/llm-logs', { items: [log], total: 1 });
    data.set('/api/llm-logs/sample', { ...log, raw_request: '{"query":"test input"}', raw_response: '{"result":"test output"}' });
    await open('monitor&view=main');
    await checkTable('.monitor-table-wrap');
    assert.equal(await page.locator('.context-pane:visible').count(), 0, 'Monitor list leaves detail actions accessible');
    await page.locator('.monitor-table-wrap tbody button').click();
    await page.locator('.monitor-detail-code').filter({ hasText: 'test input' }).waitFor();
    assert(await page.locator('.monitor-detail .monitor-cost-badge').evaluate((badge) =>
      badge.scrollWidth <= badge.clientWidth + 1), 'Cost label fits the detail card');
    await page.locator('#monitor-detail-tab-response').click();
    assert.match(await page.locator('.monitor-detail-code').textContent(), /test output/);
    await page.keyboard.press('Escape');

    await open('settings&section=providers&view=main');
    await page.locator('#provider-api-mode').selectOption('openai_images');
    await page.locator('#provider-models').fill('image-1');
    const options = page.locator('.image-model-config-list');
    await options.locator('.image-model-field').last().waitFor();
    assert(await options.evaluate((node) => node.scrollWidth <= node.clientWidth + 1), 'Image options must fit the panel');
    await options.locator('select').last().selectOption('high');
    assert.equal(await options.locator('select').last().inputValue(), 'high');

    await open('tools&view=list');
    await page.locator('.tools-nav .list-item').filter({ hasText: '图片生成' }).click();
    const setup = page.getByRole('button', { name: '打开模型提供商设置' });
    await setup.click();
    await page.locator('.workspace-return:visible').click();
    await setup.waitFor();
    data.set('/api/model-providers', [{ id: 'image', provider_type: 'openai_images', name: 'Image provider', models: ['image-1'], model_configs: [] }]);
    await page.reload();
    await page.locator('#image-generation-provider').waitFor();
    assert.match(await page.locator('#image-generation-provider').textContent(), /Image provider/);
    assert.deepEqual(errors, []);
    console.log('Mobile theme, port validation, proxy editing, log details and image setup return passed');
  } finally {
    await page.close();
  }
}

async function checkFirstChat(browser, url) {
  const data = fixtures('zh');
  data.set('/api/agents/a/conversations', []);
  const writes = [];
  const { page, errors } = await mockPage(browser, url, 390, data, (method, path, body) => {
    writes.push([method, path]);
    if (method === 'POST' && path === '/api/model-providers') {
      const provider = { ...body, id: 'local' };
      data.set(path, [provider]);
      return provider;
    }
    if (method === 'PUT' && path === '/api/agents/a') {
      const updated = { ...agent, ...body };
      data.set('/api/agents', [updated]);
      return updated;
    }
  });
  try {
    await page.goto(`${url}#page=chat&agent=a&view=main`);
    await page.getByRole('button', { name: '配置模型服务' }).click();
    await page.getByRole('button', { name: '选择模板' }).click();
    await page.getByRole('button', { name: /DeepSeek 官方 API/ }).click();
    assert.equal(await page.locator('.provider-editor [aria-invalid="true"]').count(), 0);
    const save = page.locator('.provider-form-actions button');
    await save.click();
    await page.locator('#provider-models[aria-invalid="true"]').waitFor();
    assert.equal(writes.length, 0);
    await page.locator('#provider-models').fill('demo');
    await save.click();
    await page.locator('#provider-picker').waitFor();
    await page.locator('.workspace-return:visible').click();

    const editor = page.locator('.chat-area textarea');
    const starter = page.locator('.chat-starters button').first();
    await starter.waitFor();
    const prompt = await starter.getAttribute('title');
    await editor.fill('草稿');
    await starter.click();
    assert.equal(await editor.inputValue(), `草稿\n${prompt}`);
    assert(await editor.evaluate((node) => node.matches(':focus')));
    await editor.press('Enter');
    assert.equal(await editor.inputValue(), `草稿\n${prompt}\n`, 'Touch Enter inserts a line break');
    await page.locator('.chat-model-toggle').click();
    await page.locator('#chat-model-options select').waitFor();
    await page.locator('.chat-area .main-back-button').click();
    await page.locator('.conversation-pane-header').getByText(agent.name).waitFor();
    assert.deepEqual(writes, [['POST', '/api/model-providers'], ['PUT', '/api/agents/a']]);
    assert.equal(data.get('/api/agents')[0].model_id, 'demo');
    assert.deepEqual(errors, []);
    console.log('First provider, return to chat, draft starters and touch keyboard passed');
  } finally {
    await page.close();
  }
}

async function checkShortcuts(browser, url) {
  const data = fixtures('en');
  const { page, errors } = await mockPage(browser, url, 1280, data, (method, path, body) => {
    if (method === 'POST' && path === '/api/tasks/1/runs') {
      const run = { id: 'run-1', task_id: '1', agent_id: 'a', status: 'running', started_at: time };
      data.set(path, [run]);
      return run;
    }
    if (method === 'PATCH' && path === '/api/tasks/1') {
      const updated = { ...data.get(path), ...body };
      data.set(path, updated);
      data.set('/api/tasks', [updated]);
      return updated;
    }
    if (method === 'POST' && path === '/api/tasks') {
      const task = { ...body, status: 'open', seq: 1, notes: '', created_at: new Date().toISOString() };
      data.set(path, [task]);
      data.set('/api/tasks/1', task);
      return task;
    }
  });
  try {
    await page.goto(`${url}#page=chat&agent=a&view=main`);
    await page.locator('.rail-search').click();
    const search = page.locator('[role="dialog"] input[type="search"]');
    await search.fill('Scheduled tasks');
    await search.press('Enter');
    const scheduled = page.locator('#task-category-scheduled[aria-expanded="true"]');
    await scheduled.waitFor();
    const rail = page.locator('.sidebar-nav');
    await rail.getByRole('button', { name: 'Tasks', exact: true }).click();
    await page.getByRole('button', { name: 'All manual tasks', pressed: true }).waitFor();
    await page.goBack();
    await scheduled.waitFor();
    assert.equal(await rail.getByRole('button', { name: 'Tasks' }).getAttribute('aria-current'), 'page');
    await page.reload();
    await scheduled.waitFor();
    await page.keyboard.press('Control+/');
    await search.fill('providers');
    await search.press('Enter');
    await page.locator('#provider-name').waitFor();
    await search.waitFor({ state: 'hidden' });
    await page.keyboard.press('Control+/');
    await search.waitFor();
    assert(await search.evaluate((node) => node.matches(':focus')));
    await search.fill('memos');
    await search.press('Enter');
    await page.locator('.quick-notes').waitFor();
    await rail.getByRole('button', { name: 'Tasks', exact: true }).click();
    await page.getByRole('button', { name: 'New manual task' }).click();
    await page.getByRole('textbox', { name: 'Title', exact: true }).fill('Review release notes');
    await page.getByRole('combobox', { name: 'Executor', exact: true }).selectOption('a');
    await page.getByRole('button', { name: 'Create task', exact: true }).click();
    await page.locator('.auto-save-status').waitFor();

    const nav = page.locator('.sidebar-nav');
    await nav.getByRole('button', { name: 'Skills', exact: true }).click();
    await page.locator('.skills-start button').click();
    await page.getByRole('dialog').waitFor();
    await page.keyboard.press('Escape');
    await nav.getByRole('button', { name: 'Tasks', exact: true }).click();
    await page.waitForURL(/page=tasks/);
    await page.locator('#task-category-manual[aria-expanded=true]').waitFor();
    await page.locator('.task-row-open').click();
    assert.equal(await page.locator('.task-execution, .task-runs-card').count(), 2);
    await page.getByRole('button', { name: 'Change type' }).click();
    await page.getByRole('menuitem', { name: /Convert to scheduled task/ }).click();
    const schedule = page.getByRole('radiogroup', { name: 'Schedule' });
    await schedule.waitFor();
    assert.equal(await schedule.getByRole('radio').count(), 3);
    await schedule.getByRole('radio', { name: 'Calendar repeat' }).check();
    await page.locator('#scheduling-frequency').selectOption('weekly');
    await page.locator('#scheduling-weekday').selectOption('5');
    await page.locator('#scheduling-time').fill('16:00');
    const saved = page.waitForResponse((response) => response.request().method() === 'PATCH' && response.url().endsWith('/api/tasks/1'));
    await page.getByRole('combobox', { name: 'Executor', exact: true }).selectOption('a');
    assert.equal(await page.locator('.task-execution input[type=checkbox]').count(), 0);
    await page.getByRole('button', { name: 'Convert', exact: true }).click();
    await saved;
    await page.locator('.auto-save-status').waitFor();
    await page.locator('.task-content textarea').fill('Review before releasing');
    assert.equal(data.get('/api/tasks/1').schedule.rule.expression, '0 16 * * 5');
    assert.equal(data.get('/api/tasks/1').schedule.enabled, undefined);

    const header = page.locator('.task-detail-header');
    const indicator = header.locator('.auto-save-status.is-saved');
    await indicator.waitFor();
    const content = await page.locator('.task-content').boundingBox();
    const execution = await page.locator('.task-execution').boundingBox();
    assert.equal(content.y, execution.y);
    assert(content.x + content.width <= execution.x);
    assert((await schedule.boundingBox()).width > content.width);

    await page.setViewportSize({ width: 1280, height: 540 });
    const pane = page.locator('.tasks-main');
    const top = (await header.boundingBox()).y;
    await pane.evaluate((node) => { node.scrollTop = node.scrollHeight; });
    assert(await pane.evaluate((node) => node.scrollTop > 0));
    assert.equal((await header.boundingBox()).y, top);
    assert(await indicator.isVisible());
    await page.locator('.task-execution-actions button').click();
    await page.locator('.toast-success').filter({ hasText: 'Sent to AI' }).waitFor();
    const toast = await page.locator('.toast-viewport').boundingBox();
    const toolbar = await header.boundingBox();
    assert(toast.y >= toolbar.y + toolbar.height && toast.y <= toolbar.y + toolbar.height + 24,
      'Task notifications should appear just below the sticky toolbar');
    assert(Math.abs(1280 - toast.x - toast.width) <= 24, 'Task notifications should align right');
    assert.deepEqual(errors, []);
    console.log('Keyboard navigation, task creation, skill import dialog and schedule editor passed');
  } finally {
    await page.close();
  }
}

async function checkAssistantWidth(browser, url, width) {
  const data = fixtures('zh');
  const call = (id) => ({ id, type: 'function', function: { name: 'terminal', arguments: '{}' } });
  const result = (id) => ({
    ...messages[0], id: 'result-' + id, role: 'tool', tool_call_id: id,
    content: JSON.stringify({ exit_code: 0, stdout: 'x'.repeat(240) }),
  });
  data.set('/api/conversations/example/messages/page', {
    has_more: false,
    messages: [
      { ...messages[0], role: 'user', content: '测试' },
      { ...messages[1], content: '', tool_calls: [call('a'), call('b')] },
      result('a'), result('b'),
      { ...messages[2], reasoning_content: '检查结果。'.repeat(40), content: '', tool_calls: [call('c')] },
      result('c'),
      { ...messages[3], content: '再检查一次', tool_calls: [call('d')] },
      result('d'),
      { ...messages[4], content: '完成' },
    ],
  });
  const { page, errors } = await mockPage(browser, url, width, data);
  try {
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await page.goto(url + '#page=chat&agent=a&view=main', { waitUntil: 'networkidle' });
    const bubble = page.locator('.message-row.assistant .message-bubble');
    await bubble.locator(':scope > .message-markdown p').filter({ hasText: '完成' }).waitFor();
    const edges = await bubble.evaluate((node) => {
      const row = node.closest('.message-row');
      const rect = row.getBoundingClientRect();
      const inset = row.querySelector('.chat-avatar').offsetWidth + parseFloat(globalThis.getComputedStyle(row).columnGap);
      return { start: rect.left + inset, end: rect.right - inset };
    });
    assert.deepEqual(await bubble.locator('.message-tool-group__count').allTextContents(), ['3', '1']);
    assert.equal(await bubble.locator(':scope > .message-markdown + .message-tool-group + .message-markdown').innerText(), '完成');
    assert.equal(await bubble.locator(':scope > .message-tool').count(), 0);
    const aligned = () => bubble.evaluate((node, { start, end }) => {
      const blocks = Array.from(node.children);
      const gap = (before, after) => after.getBoundingClientRect().top - before.getBoundingClientRect().bottom;
      const sameWidth = [node, ...node.children].every((block) => {
        const { left, right } = block.getBoundingClientRect();
        return Math.abs(left - start) <= 1 && Math.abs(right - end) <= 1;
      });
      return sameWidth && node.scrollWidth <= node.clientWidth + 1
        && blocks.every((block, index) => !index || Math.abs(gap(blocks[index - 1], block) - 8) <= 1);
    }, edges);
    assert(await aligned(), 'Collapsed assistant blocks at ' + width);
    for (const toggle of ['.message-tool-group__toggle', '.message-reasoning__toggle', '.message-tool__toggle']) {
      await bubble.locator(toggle).last().click();
      assert(await aligned(), 'Assistant edges after expanding ' + toggle + ' at ' + width);
    }
    assert.deepEqual(errors, []);
  } finally {
    await page.close();
  }
}

async function checkToolDescriptions(browser, url) {
  const data = fixtures('zh');
  const description = '通过桌面端插件编辑设计稿。Create frames, text and components. '.repeat(3);
  const server = {
    id: 'remote', name: 'Design', enabled: true, description,
    tools: [{ tool_id: 'draw', name: 'draw', enabled: true, description: description + 'x'.repeat(120) }],
  };
  data.set('/api/agents/a/mcp-config', {
    defaults: [server], effective: [server],
    overrides: { servers: [{ server_id: server.id, enabled: true }], tools: [] },
  });
  const { page, errors } = await mockPage(browser, url, 1440, data);
  const checkWidth = async (selector) => {
    const metrics = await page.locator(selector).evaluate((node) => ({
      width: node.offsetWidth, available: node.parentElement.clientWidth, scroll: node.scrollWidth,
    }));
    assert(metrics.width > 0 && Math.abs(metrics.width - metrics.available) <= 1 && metrics.scroll <= metrics.width + 1,
      selector + ' should fill its column and wrap: ' + JSON.stringify(metrics));
  };
  try {
    for (const width of [1440, 921, 390, 320]) {
      await page.setViewportSize({ width, height: 900 });
      await page.goto(url + '?descriptions=' + width + '#page=agents&agent=a&view=main');
      await page.locator('#agent-config-tab-tools').click();
      await checkWidth('.mcp-agent-tool-row .agent-tool-row__body small');
      await page.locator('.mcp-agent-tool-row .agent-tool-edit').click();
      await page.locator('.mcp-tool-details .expandable-description button').click();
      await checkWidth('.tool-options .pane-title-block p');
      await checkWidth('.mcp-tools-toolbar .settings-section-title p');
      await checkWidth('.mcp-tool-details .expandable-description p');
      assert(await page.locator('.tool-options').evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
        'MCP details overflow at ' + width);
    }
    assert.deepEqual(errors, []);
  } finally {
    await page.close();
  }
}

async function checkTypography(browser, url, language) {
  const data = fixtures(language);
  const content = [
    '| 文件 | 说明 |\n| --- | --- |\n| notes.md | Summary |',
    '这是用于测试中英文混排与正文宽度的示例。'.repeat(8),
    '## Summary',
    'Compare the latest changes with the previous report. '.repeat(8),
    '### Details',
    '使用API调用GPT4需要128 GB空间，执行 `npm run build` 查看结果。',
    'Long identifier: `' + 'x'.repeat(140) + '`',
    '1. First step\n2. Second step',
    '- Item',
    '> Summary',
    '```js\nconst value = "' + 'x'.repeat(140) + '";\n```',
  ].join('\n\n');
  data.set('/api/conversations/example/messages/page', { messages: [{ ...messages[0], content }], has_more: false });
  data.set('/api/tools/mcp', [{
    id: 'remote', name: 'Remote', enabled: true, status: 'ready', description: '', tags: [], tools: [],
    transport: { type: 'streamable_http', url: 'https://example.invalid/mcp', headers: {}, timeout_ms: 30000 },
  }]);
  data.set('/api/tools/mcp/remote/auth', {
    status: 'idle', browser_opened: false, last_success_at: time, authorize_url: 'https://example.invalid/oauth',
    last_error: 'Authorization failed: ' + 'x'.repeat(100),
  });
  const { page, errors } = await mockPage(browser, url, 1440, data);
  const open = async (route, width) => {
    await page.setViewportSize({ width, height: 900 });
    await page.goto(url + '?type=' + route + '#page=' + route + '&agent=a&view=main', { waitUntil: 'networkidle' });
    await page.evaluate(() => globalThis.document.fonts.ready);
  };

  try {
    await open('chat', 1440);
    const markdown = page.locator('.message-markdown');
    await markdown.locator('pre code').waitFor();
    const metrics = await markdown.evaluate((node) => {
      const style = (selector) => globalThis.getComputedStyle(node.querySelector(selector));
      return {
        width: node.clientWidth,
        blocks: ['p', 'ol', 'ul', 'blockquote', 'h2', 'h3', '.markdown-table-wrap', '.code-block-wrap']
          .map((selector) => node.querySelector(':scope > ' + selector).offsetWidth),
        h2: parseFloat(style('h2').fontSize), h3: parseFloat(style('h3').fontSize),
        above: parseFloat(style('h2').marginTop), below: parseFloat(style('h2 + p').marginTop),
      };
    });
    assert(metrics.width > 0 && metrics.blocks.every((w) => Math.abs(w - metrics.width) <= 1),
      'Assistant text, tables and fenced code should share the full message width');
    assert(metrics.h2 > metrics.h3 && metrics.above > metrics.below, 'Heading hierarchy and grouping');
    await open('chat', 390);
    await markdown.locator('p > code').nth(1).waitFor();
    assert(await markdown.locator('p > code').evaluateAll(([command, identifier]) =>
      command.getClientRects().length === 1 && identifier.offsetWidth <= identifier.parentElement.clientWidth + 1
        && identifier.scrollWidth <= identifier.clientWidth + 1), 'Short commands stay together and long identifiers wrap');

    await open('monitor', 921);
    const labels = page.locator('.monitor-status-scope-item .list-item-body strong');
    await labels.first().waitFor();
    assert(await labels.evaluateAll((nodes) => nodes.every((n) => n.scrollWidth <= n.clientWidth + 1)), 'Monitor filter titles');
    await open('monitor', 320);
    const hint = page.locator('.monitor-header-hint');
    await hint.waitFor();
    assert(await hint.evaluate((node) => {
      const text = node.firstChild;
      const start = text.data.indexOf('30');
      if (start < 0) return false;
      const range = node.ownerDocument.createRange();
      range.setStart(text, start);
      range.setEnd(text, start + 4);
      return new Set([...range.getClientRects()].map((r) => r.top)).size === 1;
    }), 'Retention amount and unit should stay on one line');

    await page.evaluate(() => globalThis.sessionStorage.setItem('weiagent:session:active-tool', JSON.stringify({ kind: 'mcp', id: 'remote' })));
    await open('tools', 320);
    await page.locator('.mcp-auth-actions button').nth(2).waitFor();
    for (const width of [320, 390, 921, 1440]) {
      await page.setViewportSize({ width, height: 900 });
      const auth = page.locator('.mcp-auth-body');
      assert(await auth.evaluate((node) => {
        const details = node.querySelector('.mcp-auth-details');
        const hint = details.lastElementChild;
        const actions = node.querySelector('.mcp-auth-actions');
        const error = node.querySelector('.mcp-error-line');
        return details.clientWidth >= 200 && hint.clientHeight <= 2 * parseFloat(globalThis.getComputedStyle(hint).lineHeight) + 1
          && error.clientWidth === node.clientWidth && error.scrollWidth <= error.clientWidth + 1
          && actions.scrollWidth <= actions.clientWidth + 1 && node.scrollWidth <= node.clientWidth + 1;
      }), 'MCP authorization text and actions at ' + width + 'px (' + language + ')');
    }
    assert.deepEqual(errors, []);
    console.log('Reading width, heading rhythm, labels, units and MCP layout passed (' + language + ')');
  } finally {
    await page.close();
  }
}

async function checkCodingDelegation(browser, url, language) {
  const data = fixtures(language);
  const base = '/api/tools/coding-agent/';
  const server = {
    id: 'server-t3', name: 'T3 Code', enabled: true, provider: 't3code', status: 'ready', last_synced_at: time,
    tools: ['orchestrator_capabilities', 't3_thread_transfer', 't3_attachment_prepare_upload', 'pull_request_merge'].map(name => ({ name })),
    transport: { type: 'streamable_http', url: 'http://127.0.0.1:3773/mcp' },
  };
  const auth = { status: 'connected' };
  const project = { id: 'repo', title: 'Alpha', workspace_root: '/work/alpha' };
  const capabilities = {
    projects: [project], runtime_mode: 'approval-required',
    providers_url: 'http://127.0.0.1:3773/settings/providers',
    providers: [{
      provider_instance_id: 'codex', driver_kind: 'codex', display_name: 'Codex',
      runtime_modes: ['approval-required'], models: [
        { id: 'standard', options: [{ id: 'effort', values: ['low', 'high'] }] }, { id: 'fast' },
        ...Array.from({ length: 7 }, (_, i) => ({ id: 'legacy-' + i })),
      ],
    }, {
      provider_instance_id: 'work + team', driver_kind: 'codex', display_name: 'Work',
      runtime_modes: ['approval-required'], models: [{ id: 'work-model' }],
    }],
  };
  const selection = { instanceId: 'codex', model: 'standard' };
  const config = structuredClone(tools);
  Object.assign(config.coding_agent, {
    enabled: true, mcp_server_id: server.id, project_id: project.id, provider_instance_id: 'codex', model: 'standard',
  });
  const enabled = language === 'en';
  data.set('/api/tools/defaults', { ...config, coding_agent: { ...config.coding_agent, enabled } });
  data.set('/api/agents/a/tools-config', { ...data.get('/api/agents/a/tools-config'), effective: config, defaults: config });
  data.set('/api/agents', [{ ...agent, model_provider_id: 'local', model_id: 'demo' }]);
  data.set('/api/model-providers', [{
    id: 'local', name: 'Example', provider_type: 'openai_compatible',
    models: ['demo'], model_configs: [], base_url: 'https://example.invalid',
  }]);
  data.set('/api/tools/mcp/server-t3/auth', auth);
  data.set(base + 'connection', { server, auth });
  data.set(base + 'capabilities', capabilities);
  data.set(base + 'readiness', { ready: enabled, next: enabled ? 'ready' : 'enable', capabilities, resolved: { project, selection } });
  data.set(base + 'runtime', {
    supported: true,
    providers: [
      {
        display_name: 'Codex', driver_kind: 'codex', installed: true, version: 'codex-cli 0.177.1',
        latest_version: language === 'en' ? '0.180.0' : '0.177.1', update_available: language === 'en',
        executable: '/Users/example/.local/bin/codex', source: 'path', login_state: 'signed_in',
        login_supported: true, logout_supported: true, install_supported: true,
      },
      ...['Claude Code', 'OpenCode', 'Gemini CLI', 'Kiro', 'Cursor', 'Muse'].map(name => ({
        display_name: name, driver_kind: name.split(' ')[0].toLowerCase(), installed: false,
        login_state: 'not_installed', install_supported: true, install_hint: 'npm install -g example',
      })),
    ],
    t3_code: {
      installed: true, running: true, managed: false, pid: null, version: 't3 v0.1.15',
      latest_version: 'v0.1.18', update_available: true, executable: '/Users/example/.local/bin/t3',
      mcp_url: server.transport.url, web_url: 'http://127.0.0.1:3773', log_path: '/tmp/t3.log',
    },
  });
  data.set(base + 'logs', { path: '/tmp/t3.log', lines: ['T3 Code server is ready.'] });
  const task = {
    id: 'job', message_id: '78', conversation_id: 'example', title: 'Test login', project, selection,
    runtime_mode: 'approval-required', status: 'needs_input', thread_id: 'thread', updated_at: time, revision: 1,
    requests: [{ requestId: 'r', questions: [{ id: 'q', question: 'Which login?', options: [{ label: 'Email' }] }] }],
  };
  const jobs = '/api/conversations/example/delegations';
  data.set(jobs, [task]);
  data.set(base + 'delegations', [task]);
  const transcript = structuredClone(messages);
  Object.assign(transcript.at(-2), { role: 'user', content: 'Delegate to Codex' });
  data.set('/api/conversations/example/messages/page', { messages: transcript, has_more: false });
  const answers = [];
  const { page, errors } = await mockPage(browser, url, 1440, data, (method, path, body) => {
    if (method === 'POST' && path === jobs + '/job/answer') {
      answers.push(body);
      Object.assign(task, { requests: [], status: 'completed', revision: 2 });
      return task;
    }
  });
  try {
    await page.addInitScript((theme) => localStorage.setItem('weiagent-theme', theme), language === 'en' ? 'light' : 'dark');
    await page.goto(url + '#page=tools&view=main');
    await page.locator('.tools-nav button').filter({ hasText: 'T3 Code' }).first().click();
    const effort = page.locator('#model-option-effort');
    const effortName = language === 'zh' ? '思考等级' : 'Reasoning effort';
    await effort.waitFor();
    assert.equal(await effort.evaluate(el => el.labels[0].textContent), effortName);
    assert.equal(await effort.locator('option').last().textContent(), language === 'zh' ? '高' : 'High');
    const advanced = page.locator('.coding-agent-technical-details > summary');
    assert(await advanced.locator('.show-advanced').isVisible());
    assert(!await page.locator('#coding-agent-timeout').isVisible());
    await advanced.press('Enter');
    assert(await advanced.locator('.hide-advanced').isVisible());
    await advanced.press('Space');
    assert(await effort.isVisible());
    const assertModelLink = async (instance) => {
      await page.evaluate(() => { globalThis.open = (url) => { globalThis.lastModelSettings = url; }; });
      await page.locator('.coding-model button').click();
      const link = new URL(await page.evaluate(() => globalThis.lastModelSettings));
      assert.equal(link.origin + link.pathname, capabilities.providers_url);
      assert.equal(link.searchParams.get('instanceId'), instance);
    };
    await assertModelLink('codex');
    assert.equal(await page.locator('.coding-agent-settings-form input[type=search]').count(), 0);
    assert.equal(await page.locator('#coding-agent-model option').count(), 10);
    if (enabled) await page.locator('.coding-status .is-ready').waitFor();
    const connection = page.locator('.coding-agent-connection-card');
    const recent = page.locator('.coding-agent-connection-card + .coding-agent-projects-card:last-child');
    assert(await recent.isVisible(), 'Recent tasks should be last, after connection settings');
    for (const summary of await page.locator('.coding-agent-settings-form > details > summary, .coding-agent-execution-card details > summary').all()) {
      await summary.click();
    }
    const runtime = page.locator('.coding-agent-runtime-card');
    await runtime.locator('[aria-controls="coding-runtime-details"]').click();
    await runtime.locator('.coding-agent-checklist summary').click();
    const done = enabled ? 7 : 6;
    await runtime.locator('.coding-agent-checklist-progress').filter({ hasText: done + '/7' }).waitFor();
    assert.equal(await runtime.locator('.coding-agent-checklist-item.is-done').count(), done);
    assert.equal(await runtime.locator('.coding-runtime-details dt:visible').count(), 2);
    assert((await runtime.boundingBox()).height < 350, 'Expanded runtime details and checklist should fit in 350px on desktop');
    const logs = runtime.locator('.coding-runtime-toolbar .coding-agent-action-group button[aria-expanded]');
    await logs.click();
    await runtime.locator('.coding-agent-log-panel pre').filter({ hasText: 'server is ready' }).waitFor();
    await logs.click();
    await runtime.locator('.coding-agent-log-panel').waitFor({ state: 'hidden' });
    const mcp = page.locator('.coding-agent-tool-details');
    await mcp.locator('summary').click();
    const filters = mcp.locator('button');
    for (const [index, count] of [4, 2, 1, 1].entries()) {
      await filters.nth(index).click();
      assert.equal(await mcp.locator('li').count(), count);
    }
    await filters.first().click();
    const functions = page.locator('.coding-agent-function-details');
    await functions.locator(':scope > summary').click();
    assert.equal(await functions.locator('.coding-agent-function-item').count(), 2);
    for (const params of await functions.locator('.coding-function-arguments summary').all()) await params.click();
    const clients = page.locator('.coding-agent-providers-card');
    const rows = clients.locator('.coding-agent-provider-row');
    const toggleClients = clients.locator('.coding-agent-provider-filter button');
    const details = rows.first().locator('button[aria-controls]');
    assert.equal(await rows.count(), 1);
    const updateButton = rows.first().getByRole('button', { name: /^(Update|更新)$/ });
    assert.equal(await updateButton.count(), language === 'en' ? 1 : 0);
    if (language === 'en') assert.match(await updateButton.getAttribute('title'), /0\.180\.0/);
    const layout = await clients.evaluate(card => {
      const rect = selector => card.querySelector('.coding-agent-provider-' + selector).getBoundingClientRect();
      const main = rect('main');
      const actions = rect('actions');
      return {
        introGap: rect('row').y - rect('intro').bottom,
        alignment: Math.abs((main.y + main.height / 2) - (actions.y + actions.height / 2)),
        footerGap: rect('filter').y - rect('row').bottom,
      };
    });
    assert(Object.values(layout).every(n => Math.abs(n) < 2), JSON.stringify(layout));
    await details.click();
    await clients.locator('.coding-agent-provider-path-row').waitFor();
    await toggleClients.click();
    assert.equal(await rows.count(), 7);
    assert(await rows.nth(1).getByRole('button', { name: /^(Install|安装)$/ }).isEnabled());
    await page.locator('.delegation-card form').waitFor();
    assert.equal(await page.locator('#model-option-effort option').count(), 3);
    for (const width of widths) {
      await page.setViewportSize({ width, height: 900 });
      const [modelBox, effortBox, modeBox, timeoutBox, unitBox] = await Promise.all([
        page.locator('#coding-agent-model'), effort, page.locator('#coding-agent-runtime-mode'),
        page.locator('.coding-agent-execution-card .timeout-input'), page.locator('#coding-agent-seconds'),
      ].map(field => field.boundingBox()));
      assert(modelBox.y < effortBox.y && effortBox.y < modeBox.y, 'Reasoning effort should follow the model at ' + width);
      const header = await advanced.boundingBox();
      const rows = await page.locator('.coding-agent-technical-details > .setting-row').all();
      for (const row of rows) {
        const box = await row.boundingBox();
        const left = box.x - header.x;
        const right = header.x + header.width - box.x - box.width;
        assert(left >= 8 && Math.abs(left - right) < 1, 'Advanced rows should be inset evenly at ' + width);
      }
      const unitInset = timeoutBox.x + timeoutBox.width - unitBox.x - unitBox.width;
      assert(unitInset >= 0 && unitInset <= 16, 'Timeout unit should align to the right at ' + width);
      const [connectionBox, recentBox] = await Promise.all([connection.boundingBox(), recent.boundingBox()]);
      assert(connectionBox.y + connectionBox.height <= recentBox.y, 'Recent tasks should be below connection settings at ' + width);
      const overflow = await page.locator('.coding-agent-settings-form').evaluate((form) =>
        [...form.querySelectorAll('div,button,summary,select,input,fieldset')].filter(node => {
          const box = node.getBoundingClientRect();
          return box.width && (box.left < -1 || box.right > globalThis.innerWidth + 1 || node.scrollWidth > node.clientWidth + 2);
        }).map(node => node.className || node.id || node.tagName));
      assert.deepEqual(overflow, [], 'Coding agent settings at ' + width + ' ' + language);
    }
    await page.setViewportSize({ width: 1440, height: 900 });
    await toggleClients.click();
    assert.equal(await rows.count(), 1);
    await details.click();
    assert.equal(await clients.locator('.coding-agent-provider-path-row').isVisible(), false);
    await page.goto(url + '?delegation#page=chat&agent=a&view=main');
    const replyCard = page.locator('.message-row.assistant .delegation-card');
    await replyCard.waitFor();
    assert.equal(await page.locator('.message-row.user .delegation-card').count(), 0);
    assert(await replyCard.evaluate(card => {
      const bubble = card.closest('.message-body').querySelector('.message-bubble').getBoundingClientRect();
      const bounds = card.getBoundingClientRect();
      return bounds.top >= bubble.bottom && Math.abs(bounds.left - bubble.left) < 1 && Math.abs(bounds.right - bubble.right) < 1;
    }), 'T3 task follows and aligns with the assistant reply');
    await replyCard.locator('input[type=radio]').check();
    await page.locator('.delegation-card button[type=submit]').click();
    await page.locator('.delegation-card form').waitFor({ state: 'detached' });
    assert.deepEqual(answers, [{ request_id: 'r', answers: { q: 'Email' } }]);
    await replyCard.locator('.delegation-continue').click();
    const continuation = page.locator('.coding-continuation');
    await continuation.getByText(task.title).waitFor();
    const input = page.locator('.composer-box textarea');
    assert.equal(await input.evaluate(el => el.ownerDocument.defaultView.getComputedStyle(el).textIndent), '0px');
    assert.equal(await continuation.locator('button').count(), 1);
    await input.fill('Check login again');
    await continuation.locator('button').click();
    assert.equal(await continuation.count(), 0);
    assert.equal(await input.inputValue(), 'Check login again');
    assert(await input.evaluate(el => el.ownerDocument.activeElement === el));
    await page.locator('.shortcut-control button:visible').first().click();
    await page.locator('.shortcut-menu button').first().click();
    // A text-only chat model can pass a screenshot to T3 without seeing its bytes.
    const screenshot = await page.locator('.composer-box').screenshot();
    await page.locator('.composer-file-input').setInputFiles({
      name: 'screenshot.png', mimeType: 'image/png', buffer: screenshot,
    });
    await page.locator('.attachment-preview img[alt="screenshot.png"]').waitFor();
    const chatEffort = page.locator('.coding-picker').getByLabel(effortName);
    await chatEffort.waitFor();
    await page.locator('.coding-picker select').nth(2).selectOption('fast');
    assert.equal(await chatEffort.count(), 0);
    assert.equal(await page.locator('.coding-picker input[type=search]').count(), 0);
    assert.equal(await page.locator('.coding-picker .coding-model option').count(), 10);
    await page.locator('.coding-picker select').nth(1).selectOption('work + team');
    await assertModelLink('work + team');
    assert.equal(await page.locator('.coding-picker .coding-model option').count(), 2);
    assert.equal(config.coding_agent.model, 'standard');
    assert.deepEqual(errors, []);
    console.log('Coding delegation, questions and layout passed (' + language + ')');
  } finally {
    await page.close();
  }
}

// Do not start the development proxy or read local application settings.
const server = await preview({ configFile: false, preview: { host: '127.0.0.1', port: 0 } });
try {
  const browser = await chromium.launch({ channel: 'chrome' });
  try {
    const url = new URL(server.resolvedUrls.local[0]);
    await Promise.all([
      ...widths.map((width) => checkViewport(browser, url, width)),
      checkSubpages(browser, url),
      checkWorkspaceUnread(browser, url),
      checkGroupAvatars(browser, url),
      checkMemoGroupSort(browser, url),
      checkMemoMarkdown(browser, url),
      checkAssistantWidth(browser, url, 1440),
      checkAssistantWidth(browser, url, 390),
      checkToolDescriptions(browser, url),
      checkTypography(browser, url, 'zh'),
      checkTypography(browser, url, 'en'),
      checkFirstChat(browser, url),
      checkSubscriptionPlan(browser, url, 1360),
      checkSubscriptionPlan(browser, url, 390),
      checkShortcuts(browser, url),
      checkCodingDelegation(browser, url, 'zh'),
      checkCodingDelegation(browser, url, 'en'),
    ]);
  } finally {
    await browser.close();
  }
} finally {
  server.httpServer.close();
}
