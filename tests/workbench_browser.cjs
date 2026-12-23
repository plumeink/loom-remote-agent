'use strict';
// Launched by workbench_e2e.py with a fresh Harness instance and a local provider.
const assert = require('node:assert/strict');
const { mkdir } = require('node:fs/promises');
const path = require('node:path');
const { chromium } = require(process.env.LOOM_PLAYWRIGHT_MODULE || 'playwright');
const { assertCenteredRow, assertFitsHorizontally } = require('./browser_layout.cjs');
const base = process.env.LOOM_BROWSER_BASE;
const image = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jV90AAAAASUVORK5CYII=';
const nextMessage = '再检查一次记录';

const button = (p, name) => p.getByRole('button', { name, exact: true });
async function openRail(p) {
  const drawer = p.locator('#sidebar-toggle');
  if (await drawer.isVisible() && await drawer.getAttribute('aria-expanded') !== 'true') await drawer.click();
}
const nav = async (p, id) => {
  if (await p.locator('#desk-panel').isHidden()) {
    await openRail(p);
    await p.locator('#settings-button').click();
    await p.locator('#desk-panel').waitFor();
  }
  await openRail(p);
  await p.locator('#desk-nav [data-section="' + id + '"]').click();
};
const agentRow = (p, id) => p.locator('#agent-list .agent-row[data-agent-id="' + id + '"]');
const newChatButton = (p, id) => p.locator('.agent-entry .agent-new-session[data-agent-id="' + id + '"]');
const isSessionCreation = r => r.request().method() === 'POST' && r.url() === base + '/api/sessions';
async function clickNewChat(p, id) {
  await openRail(p);
  await newChatButton(p, id).click();
}
function assertInheritsResources(request, id) {
  const body = request.postDataJSON();
  assert.equal(body.agent_id, id);
  assert.ok(!('workspaces' in body));
  assert.ok(!('services' in body));
}
async function newChat(p, id, {chooseWorkspace = false} = {}) {
  const created = p.waitForResponse(isSessionCreation);
  await clickNewChat(p, id);
  if (chooseWorkspace) await p.locator('#new-session-create').click();
  const response = await created;
  assert.ok(response.ok());
  assertInheritsResources(response.request(), id);
  assert.ok(await p.locator('#new-session-dialog').isHidden());
  const session = await response.json();
  assert.equal(session.agent_id, id);
  await p.waitForURL(url => new URLSearchParams(url.hash.slice(1)).get('session') === session.id);
  await p.locator('#prompt:enabled').waitFor();
  return session;
}
async function selectAgent(p, id) {
  await openRail(p);
  const agent = agentRow(p, id);
  if (await agent.getAttribute('aria-expanded') !== 'true') await agent.click();
  await p.locator('#agent-list .agent-row[data-agent-id="' + id + '"][aria-expanded=true]').waitFor();
}
const row = (p, text) => p.locator('#desk-content button.desk-row').filter({ hasText: text });
const field = (p, name) => p.locator('#desk-form [name="' + name + '"]');

async function read(path, token = 'admin-token') {
  const res = await fetch(base + '/api/' + path, { headers: { Authorization: 'Bearer ' + token } });
  assert.equal(res.status, 200, path);
  return res.json();
}

async function login(p, token, location = '') {
  await p.goto(base + '/webui/' + location);
  await p.locator('#connection-button').click();
  await p.locator('#token-input').fill(token);
  await p.locator('#credential-save').click();
  await p.locator('#credential-dialog').waitFor({ state: 'hidden' });
  await p.locator('#desk-nav [data-section=runs]').waitFor({state:'attached'});
}

async function submit(p, name = '保存') {
  const dialog = p.locator('#desk-dialog');
  await button(dialog, name).click();
  await dialog.waitFor({ state: 'hidden' });
}

async function send(p, message) {
  await p.locator('#prompt').fill(message);
  const receipt = p.waitForResponse(
    (r) => r.request().method() === 'POST' && r.url().endsWith('/deliveries'),
  );
  await p.locator('#send').click();
  const result = await receipt;
  assert.ok(result.ok());
  return result.json();
}

async function waitRun(id, status) {
  for (let i = 0; i < 100; i++) {
    const r = await read('runs/' + id);
    if (r.status === status) return r;
    assert.ok(!['failed', 'cancelled'].includes(r.status), JSON.stringify(r));
    await new Promise((resolve) => setTimeout(resolve, 120));
  }
  assert.fail('Run ' + id + ' did not reach ' + status);
}

async function capture(page, name) {
  const dir = process.env.LOOM_WORKBENCH_SCREENSHOTS;
  if (!dir) return;
  await mkdir(dir, {recursive:true});
  await page.screenshot({path:path.join(dir, name + '.png'), animations:'disabled'});
}

async function assertBundledFonts(page) {
  const result = await page.evaluate(async () => {
    await document.fonts.ready;
    const faces = name => [...document.fonts].filter(f => f.family.replace(/['"]/g, '') === name);
    const loaded = face => face.status === 'loaded';
    const inter = faces('Inter').some(loaded);
    const chinese = faces('Noto Sans SC');
    const initial = chinese.filter(loaded).length;
    // Find an unused Han range from the actual stylesheet, independent of how it is split.
    const han = /U\+([4-9][0-9A-F]{3})\b/i;
    const next = chinese.find(f => f.status === 'unloaded' && han.test(f.unicodeRange));
    if (next) {
      const probe = document.createElement('span');
      probe.textContent = String.fromCodePoint(parseInt(next.unicodeRange.match(han)[1], 16));
      document.body.append(probe);
      probe.getBoundingClientRect();
      await document.fonts.ready;
      probe.remove();
    }
    const urls = performance.getEntriesByType('resource')
      .map(entry => new URL(entry.name)).filter(url => url.pathname.endsWith('.woff2'));
    return {inter, initial, onDemand: next?.status, local: urls.length > 0 &&
      urls.every(url => url.origin === location.origin && url.pathname.startsWith('/webui/fonts/'))};
  });
  assert.ok(result.inter && result.initial > 0, 'The UI should render both Inter and Noto Sans SC');
  assert.equal(result.onDemand, 'loaded', 'A new Han character should load a previously unused font subset');
  assert.ok(result.local, 'Font requests must use bundled WebUI assets');
}

async function consoleWorkflow(p) {
  const recentRuns = p.locator('#overview-runs');
  const recentSessions = p.locator('#overview-sessions');
  await p.locator('#settings-button').click();
  await p.getByRole('heading', {name:'总览', exact:true}).waitFor();
  await recentRuns.getByText('暂无运行记录', {exact:true}).waitFor();
  assert.equal(await p.locator('#desk-nav [data-section=overview]').getAttribute('aria-current'), 'page');
  const overviewApi = '**/api/console/overview';
  await p.route(overviewApi, route => route.fulfill({status:503, contentType:'application/json', body:'{}'}));
  try {
    await p.locator('#desk-refresh').click();
    await p.locator('#desk-content').getByText(/读取失败/).first().waitFor();
    await button(p.locator('#overview-agents'), '查看 Agent 配置 · 工作助手').waitFor();
  } finally {
    await p.unroute(overviewApi);
  }
  await button(p.locator('#desk-content'), '重试').click();
  await recentRuns.getByText('暂无运行记录', {exact:true}).waitFor();

  await button(p.locator('#overview-agents'), '与 工作助手 对话').click();
  await newChat(p, 'desktop');
  const handoff = await send(p, '整理本次发布的交接事项');
  await waitRun(handoff.run_id, 'completed');
  await p.locator('#messages').getByRole('cell', {name:'值班', exact:true}).waitFor();
  await p.locator('#session-usage [data-metric=tokens]').filter({hasText:/^1K$/}).waitFor();
  await newChat(p, 'desktop');
  const pending = await send(p, '核对生产发布的审计记录');
  await waitRun(pending.run_id, 'waiting');

  await newChat(p, 'monitor');
  const live = await send(p, '检查当前发布队列的执行进度');
  await p.locator('#messages').getByText('已读取发布队列。', {exact:true}).waitFor();
  await assertBundledFonts(p);
  const draft = '发布前再确认一次值班安排。';
  await p.locator('#prompt').fill(draft);
  // The gated stream has an elapsed time but no token receipt yet.
  const liveUsage = p.locator('.work-live .run-usage[data-run-id="' + live.run_id + '"]');
  // Wait for the in-flight model usage snapshot and the send animation to settle.
  // The earlier acceptance snapshot can still show zero while the stream opens.
  await liveUsage.filter({hasNotText:/token/i}).waitFor();
  await p.locator('#send .send-plane').evaluate(node => Promise.all(node.getAnimations().map(a => a.finished)));
  const elapsed = await liveUsage.innerText();
  assert.match(elapsed, /秒/);
  assert.doesNotMatch(elapsed, /token/i);
  assert.doesNotMatch(await liveUsage.getAttribute('title'), /—\s*token/i);
  const desktop = p.viewportSize();
  for (const size of [desktop, {width:768,height:900}, {width:390,height:844}, {width:320,height:640}]) {
    await p.setViewportSize(size);
    await capture(p, 'running-' + size.width);
    await assertFitsHorizontally(p, '.thread-header', '#conversation-scroll', '.work-live',
      '#composer', '.composer-actions', '#session-usage');
    await assertCenteredRow(p, '.work-live', ['.work-live-line', '.work-signal', '.work-inspect', '.run-usage']);
    const sizes = await p.locator('.work-live :is(.work-live-line, .work-inspect, .run-usage)')
      .evaluateAll(nodes => nodes.map(node => getComputedStyle(node).fontSize));
    assert.deepEqual(sizes, ['14px', '14px', '14px'], 'Run status, action and elapsed time at ' + size.width + 'px');
    await assertCenteredRow(p, '.composer-actions', ['#attach-image', '#goal-toggle', '#stop-run', '#send']);
  }
  await p.setViewportSize(desktop);
  await nav(p, 'overview');
  const active = recentRuns.locator('[data-run-id="' + live.run_id + '"]');
  await active.waitFor();
  assert.match(await active.innerText(), /运行中/);
  assert.match(await active.innerText(), /检查当前发布队列的执行进度/);
  assert.match(await recentRuns.locator('[data-run-id="' + pending.run_id + '"]').innerText(), /等待/);
  await recentSessions.locator('[data-session-id="' + handoff.session_id + '"]').waitFor();
  await assertFitsHorizontally(p, '.thread-header', '#desk-panel', '#desk-content');
  await assertCenteredRow(p, '.thread-header', ['#desk-title', '#desk-refresh', '#desk-chat']);
  await capture(p, 'overview-desktop');
  await active.click();
  await p.locator('#desk-content .run-usage-details[data-run-id="' + live.run_id + '"]').waitFor();
  await p.goBack();
  await recentRuns.locator('[data-run-id="' + live.run_id + '"]').waitFor();
  await p.goForward();
  await p.locator('#desk-content .run-usage-details[data-run-id="' + live.run_id + '"]').waitFor();

  await p.setViewportSize({width:390, height:844});
  await p.locator('#sidebar-toggle').click();
  await p.locator('#desk-nav [data-section=agents]').waitFor();
  await capture(p, 'navigation-mobile');
  await nav(p, 'agents');
  assert.equal(await p.locator('#sidebar-toggle').getAttribute('aria-expanded'), 'false');
  await assertFitsHorizontally(p, '.thread-header', '#desk-panel', '#desk-content');
  await assertCenteredRow(p, '.thread-header', ['#desk-title', '#desk-refresh', '#desk-chat']);
  await row(p, '巡检助手').click();
  await button(p, '编辑 Agent').click();
  await checkAppearance(p.locator('#desk-dialog'), 'cat', 'anime');
  await assertFitsHorizontally(p, '#desk-dialog', '#desk-form');
  await assertCenteredRow(p, '#desk-dialog .desk-dialog-head', ['h2', 'button']);
  await field(p, 'description').fill('用于核对云端发布与巡检记录。');
  await submit(p);
  assert.equal((await read('agents/monitor')).description, '用于核对云端发布与巡检记录。');
  assert.deepEqual((await read('agents/monitor')).webui.avatar, {preset:'original'});

  // The model emits its final chunk only after the real UI has switched to management.
  assert.equal((await read('runs/' + live.run_id)).status, 'running');
  const sampled = async () => (await read('sessions/' + live.session_id + '/usage')).suggestions.calls.total;
  assert.equal(await sampled(), 0, 'No sampling while the assistant is streaming');
  assert.equal((await fetch(process.env.LOOM_BROWSER_RELEASE, {method:'POST'})).status, 204);
  await waitRun(live.run_id, 'completed');
  const finalText = p.locator('#messages').getByText('当前批次的检查均已结束，可以开始发布。', {exact:true});
  await finalText.waitFor({state:'attached'});
  await p.setViewportSize({width:1440, height:900});
  await p.locator('#desk-chat').click();
  await finalText.waitFor();
  assert.equal(await p.locator('#prompt').inputValue(), draft);
  assert.equal(await sampled(), 0, 'An existing draft takes precedence over automatic suggestions');
  assert.equal(await p.locator('#messages .message-assistant').count(), 1);
  assert.equal(new URLSearchParams(new URL(p.url()).hash.slice(1)).get('session'), live.session_id);

  await nav(p, 'overview');
  await recentSessions.locator('[data-session-id="' + handoff.session_id + '"]').click();
  await p.locator('#messages').getByRole('cell', {name:'值班', exact:true}).waitFor();
  assert.equal(new URLSearchParams(new URL(p.url()).hash.slice(1)).get('session'), handoff.session_id);
  await capture(p, 'conversation-desktop');
  const currentAgent = agentRow(p, 'desktop');
  await currentAgent.click();
  assert.ok(await p.locator('#session-list').isHidden());
  assert.equal(await p.locator('#messages').getByRole('cell', {name:'值班', exact:true}).isVisible(), true);
  await currentAgent.click();
  await p.locator('#session-list .session-button[aria-current=true]').waitFor();

  // Navigate through the agent's actual session list on a phone. Selecting a
  // different agent leaves its sessions in reach; selecting a session closes the drawer.
  await p.setViewportSize({width:390, height:844});
  await capture(p, 'conversation-mobile');
  const longTitle = '下次上线前复核最近的部署记录、值班安排和所有待验证的审计项';
  const named = await p.request.post(base + '/api/sessions', {
    headers: {Authorization:'Bearer admin-token'}, data:{agent_id:'monitor', title:longTitle},
  });
  assert.ok(named.ok());
  await selectAgent(p, 'monitor');
  const activeSessions = p.locator('.agent-entry:has(.agent-row[aria-expanded=true]) #session-list');
  await activeSessions.getByRole('button', {name:'检查当前发布队列的执行进度'}).waitFor();
  const clippedTitle = activeSessions.getByRole('button', {name:longTitle, exact:true});
  assert.equal(await clippedTitle.getAttribute('title'), longTitle);
  assert.ok(await clippedTitle.evaluate(node =>
    node.scrollWidth > node.clientWidth && getComputedStyle(node).textOverflow === 'ellipsis'
  ), 'Long session titles fit the rail while keeping their full accessible name');
  assert.equal(await activeSessions.getByRole('button', {name:'整理本次发布的交接事项'}).count(), 0);
  await selectAgent(p, 'desktop');
  await activeSessions.getByRole('button', {name:'核对生产发布的审计记录'}).waitFor();
  await capture(p, 'conversation-navigation-mobile');
  await activeSessions.getByRole('button', {name:'核对生产发布的审计记录'}).click();
  await p.waitForURL(url => new URLSearchParams(url.hash.slice(1)).get('session') === pending.session_id);
  assert.equal(await p.locator('#sidebar-toggle').getAttribute('aria-expanded'), 'false');
  await nav(p, 'overview');
  await p.locator('#desk-chat').click();
  await p.waitForURL(url => new URLSearchParams(url.hash.slice(1)).get('session') === pending.session_id);
  assert.ok(await p.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await p.setViewportSize({width:1440, height:900});
}

async function usageFigures(page) {
  const created = await page.request.post(base + '/api/sessions', {
    headers: {Authorization:'Bearer admin-token'}, data:{agent_id:'desktop'},
  });
  assert.ok(created.ok());
  const session = await created.json();
  const link = '#agent=desktop&session=' + session.id;
  await login(page, 'admin-token', link);
  const input = page.locator('#prompt');
  const suggestionURL = base + '/api/sessions/' + session.id + '/suggestions';
  const samples = [];
  const record = request => {
    if (request.url() === suggestionURL && request.method() === 'POST') samples.push(request.postDataJSON());
  };
  page.on('request', record);
  const meter = page.locator('#session-usage');
  const metric = name => meter.locator('[data-metric="' + name + '"]');
  const replies = [];
  for (const [prompt, runTokens, sessionTokens] of [['统计第一轮',100,130], ['统计第二轮',150,310]]) {
    const job = await send(page,prompt);
    assert.equal(job.session_id, session.id, 'The requested session deep link must own the new Run');
    await waitRun(job.run_id,'completed');
    const receipt = page.locator('#messages .run-usage[data-run-id="' + job.run_id + '"]');
    await receipt.filter({hasText:runTokens + ' token'}).first().waitFor();
    await page.locator('#prompt[placeholder="' + nextMessage + '"]').waitFor();
    assert.equal(await input.inputValue(), '', 'Suggestion is not a draft until accepted');
    replies.push(job.run_id);
    assert.deepEqual(samples.map(s => [s.automatic, s.after_reply_id]), replies.map(id => [true, id]));
    await metric('tokens').filter({hasText:new RegExp('^'+sessionTokens+'$')}).waitFor();
    assert.match(await receipt.first().textContent(), /秒/);
    if (replies.length === 1) {
      const before = await read('sessions/' + session.id + '/context/items');
      await input.press('Shift+Tab');
      assert.equal(await input.inputValue(), '');
      assert.ok(await input.evaluate(node => node !== document.activeElement));
      await input.press('Tab');
      await page.waitForFunction(text => document.querySelector('#prompt').value === text, nextMessage);
      await input.fill('改写推荐');
      await input.press('Tab');
      assert.equal(await input.inputValue(), '改写推荐');
      assert.ok(await input.evaluate(node => node !== document.activeElement));
      assert.deepEqual(await read('sessions/' + session.id + '/context/items'), before);
    } else {
      await input.fill('我自己写');
      await input.fill('');
      assert.notEqual(await input.getAttribute('placeholder'), nextMessage);
    }
  }
  await meter.locator('summary').click();
  assert.match(await meter.innerText(), /50%/);
  assert.match(await metric('speed').textContent(), /tok\/s/);
  const snapshot = await read('sessions/' + session.id + '/usage');
  assert.equal(snapshot.runs.length,2);
  assert.deepEqual([snapshot.tokens.input,snapshot.tokens.output,snapshot.tokens.total],[248,62,310]);
  assert.equal(snapshot.suggestions.calls.total, 2);
  assert.equal(snapshot.suggestions.tokens.total, 60);
  assert.equal(snapshot.cache.hit_rate,0.5);
  assert.ok(snapshot.speed.output_tokens_per_second > 0);
  const last = snapshot.runs.find(run => run.tokens.total===150);
  assert.ok(last.elapsed_ms > 0);
  await page.keyboard.press('Escape');
  await button(page.locator('.message-assistant').last(),'查看本轮').click();
  const detail = page.locator('#desk-content [data-run-id="' + last.run_id + '"]');
  await detail.waitFor();
  assert.match(await detail.innerText(), /150 token/);
  assert.match(await detail.innerText(), /总耗时/);
  const forbidden = await page.request.get(base + '/api/sessions/' + session.id + '/usage',{
    headers:{Authorization:'Bearer other-token'},
  });
  assert.equal(forbidden.status(),404);
  await page.goto(base + '/webui/' + link);
  await page.reload();
  await metric('tokens').filter({hasText:/^310$/}).waitFor();
  assert.equal(samples.length, 2, 'Opening completed history must not sample it again');
  // Hold a real result until the user has typed and cleared a draft.
  await page.route(suggestionURL, async route => {
    const response = await route.fetch();
    await input.fill('先不采用');
    await input.fill('');
    await route.fulfill({response});
  }, {times: 1});
  await page.locator('#suggest-next').click();
  await metric('tokens').filter({hasText:/^340$/}).waitFor();
  assert.equal(samples.length, 3);
  assert.notEqual(samples[2].automatic, true);
  assert.notEqual(await input.getAttribute('placeholder'), nextMessage);
  assert.equal(await input.inputValue(), '');
  await page.locator('#suggest-next').click();
  await page.locator('#prompt[placeholder="' + nextMessage + '"]').waitFor();
  await input.press('Escape');
  assert.notEqual(await input.getAttribute('placeholder'), nextMessage);
  assert.equal(await input.inputValue(), '');
  assert.equal(await page.locator('#suggested-draft').isHidden(), true);
  page.off('request', record);
  const afterSuggestion = await read('sessions/' + session.id + '/usage');
  assert.deepEqual(afterSuggestion.runs.map(r=>r.tokens.total).sort((a,b)=>a-b), [100,150]);
  await page.setViewportSize({width:390,height:844});
  await meter.locator('summary').click();
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
  await page.keyboard.press('Escape');
  await page.setViewportSize({width:1280,height:840});
}

async function sessionControls(page) {
  const create = async () => {
    const res = await page.request.post(base + '/api/sessions', {
      headers: {Authorization:'Bearer admin-token'}, data:{agent_id:'desktop'},
    });
    assert.ok(res.ok());
    const session = await res.json();
    await login(page, 'admin-token', '#agent=desktop&session=' + session.id);
    return session.id;
  };
  const sid = await create();
  const path = '/api/sessions/' + sid + '/control';
  const run = page.locator('#send[aria-label="运行"]:enabled');
  await run.waitFor();
  const label = page.locator('#send-label');
  await label.filter({hasText:/^运行$/}).waitFor();
  assert.ok(await page.locator('#run-hint').isVisible());
  assert.ok(await page.locator('#send-keys').isHidden());
  await page.locator('#goal-toggle').click();
  assert.ok(await label.isHidden());
  assert.ok(await page.locator('#send').isDisabled());
  await page.locator('#goal-toggle').click();
  await page.locator('#prompt').fill('普通消息');
  assert.ok(await label.isHidden());
  assert.ok(await page.locator('#send-keys').isVisible());
  assert.ok(await button(page, '发送消息').isEnabled());
  await page.locator('#prompt').fill('');
  const attempts = [];
  await page.route('**' + path, async route => {
    attempts.push({body:route.request().postDataJSON(), key:route.request().headers()['idempotency-key']});
    if (attempts.length === 1) {
      const response = await route.fetch();
      assert.ok(response.ok());
      return route.abort('failed');  // committed, but the browser lost the response
    }
    await route.continue();
  });
  await page.locator('#prompt').press('Enter');
  assert.equal(attempts.length, 0);
  await run.evaluate(button => { button.click(); button.click(); });
  await page.locator('#status').filter({hasText:'继续运行失败'}).waitFor();
  assert.equal(attempts.length, 1);
  const received = page.waitForResponse(res => res.url().endsWith(path) && res.ok());
  await run.click();
  const receipt = await (await received).json();
  await waitRun(receipt.run_id, 'completed');
  assert.deepEqual(attempts[0].body, {action:'continue', expected_previous_run_id:null});
  assert.ok(attempts[0].key);
  assert.deepEqual(attempts, [attempts[0], attempts[0]]);
  await page.unroute('**' + path);
  assert.equal((await read('sessions/' + sid + '/runs')).length, 1);
  await page.locator('#messages .message-system').filter({hasText:'继续运行'}).waitFor();
  assert.equal(await page.locator('#messages .message-user').count(), 0);

  for (const width of [320, 768, 1280]) {
    await page.setViewportSize({width, height:800});
    await label.filter({hasText:/^继续运行$/}).waitFor();
    const exposed = await label.evaluate(node => {
      const rect = node.getBoundingClientRect();
      const button = node.closest('button');
      return rect.width > 0 && rect.left >= 0 && rect.right <= window.innerWidth &&
        rect.top >= 0 && rect.bottom <= window.innerHeight &&
        button.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
    });
    assert.ok(exposed, 'continue label visible and clickable at width ' + width);
  }
  const next = page.waitForResponse(res => res.url().endsWith(path) && res.ok());
  await button(page, '继续运行').click();
  const continued = await next;
  assert.equal(continued.request().postDataJSON().expected_previous_run_id, receipt.run_id);
  const previous = (await continued.json()).run_id;
  await waitRun(previous, 'completed');
  await page.locator('#messages .message-system').nth(1).waitFor();
  await page.locator('#send[aria-label="继续运行"]:enabled').waitFor();

  const concurrent = await page.request.post(base + path, {
    headers: {Authorization:'Bearer admin-token', 'Idempotency-Key':'another-tab'},
    data:{action:'continue', expected_previous_run_id:previous},
  });
  assert.ok(concurrent.ok());
  await waitRun((await concurrent.json()).run_id, 'completed');
  const conflict = page.waitForResponse(res => res.url().endsWith(path) && res.status() === 409);
  await button(page, '继续运行').click();
  await conflict;
  await page.locator('#status').filter({hasText:'会话状态已变化'}).waitFor();
  assert.equal((await read('sessions/' + sid + '/runs')).length, 3);

  const other = await create();
  const waiting = await send(page, '核对生产发布的审计记录');
  await waitRun(waiting.run_id, 'waiting');
  await page.locator('#stop-run').waitFor();
  assert.ok(await label.isHidden());
  assert.ok(await page.locator('#send').isDisabled());
  await page.locator('#prompt').fill('之后再核对');
  const stopped = page.waitForResponse(res => res.url().endsWith('/' + other + '/control') && res.ok());
  await page.locator('#stop-run').click();
  assert.deepEqual((await stopped).request().postDataJSON(), {action:'stop', run_id:waiting.run_id});
  await waitRun(waiting.run_id, 'cancelled');
  await page.locator('#messages .message-system').filter({hasText:'停止运行'}).waitFor();
  assert.equal((await read('sessions/' + other + '/usage')).suggestions.calls.total, 0);
  assert.equal(await page.locator('#prompt').inputValue(), '之后再核对');
  assert.equal(await page.locator('#messages .message-user').count(), 1);
}

async function pluginSuggestion(p) {
  const suggestion = {label: '查看 <em>状态</em>', prompt: '请列出 <strong>当前状态</strong>。'};
  const tools = await read('agents/desktop/tools','user-token');
  assert.deepEqual(tools.find(t => t.id === 'inspection.status').webui.suggestion,suggestion);
  const reader = await read('agents/author/tools','user-token');
  assert.ok(reader.every(t => t.id !== 'inspection.status'));
  await selectAgent(p, 'author');
  await newChatButton(p, 'author').waitFor();
  assert.equal(await button(p, suggestion.label).count(),0);
  await selectAgent(p, 'desktop');
  const card = button(p, suggestion.label);
  await card.waitFor();
  assert.equal(await card.textContent(),suggestion.label);
  assert.equal(await card.locator('*').count(),0);
  const before = await read('events', 'user-token');
  await card.click();
  await p.waitForFunction(text => document.querySelector('#prompt').value === text,suggestion.prompt);
  assert.deepEqual(await read('events', 'user-token'),before);
  const disabled = await p.request.patch(base + '/api/plugins/inspection',{
    headers: {Authorization:'Bearer admin-token'},data:{enabled:false},
  });
  assert.ok(disabled.ok());
  await p.locator('#prompt').fill('');
  await card.click();
  await p.getByText('可用工具已更新，请重新选择。',{exact:true}).waitFor();
  assert.equal(await card.count(),0);
  assert.equal(await p.locator('#prompt').inputValue(),'');
}

async function copyFeedback(p, answer, markdown) {
  // Exercise both paths without touching the computer's clipboard.
  await p.evaluate(() => {
    window.copied = [];
    Object.defineProperty(navigator, 'clipboard', {configurable:true, value:{
      writeText: async value => window.copied.push(value),
    }});
  });
  const code = answer.locator('.md-code-head button');
  const reply = answer.locator('.reply-actions .copy-feedback');
  try {
    await code.click();
    await answer.locator('.md-code-head [data-result=success]').waitFor();
    assert.equal(await code.getAttribute('aria-label'), '已复制');
    await reply.click();
    await answer.locator('.reply-actions [data-result=success]').waitFor();
    assert.deepEqual(await p.evaluate(() => window.copied), ['<b>原文</b>', markdown]);
    await p.evaluate(() => {
      navigator.clipboard.writeText = async () => { throw Error('Denied'); };
      document.execCommand = () => false;
    });
    await reply.click();
    await answer.locator('.reply-actions [data-result=error]').waitFor();
    assert.equal(await reply.getAttribute('aria-label'), '复制失败');
    await answer.locator('.reply-actions .copy-feedback[aria-label="复制"]').waitFor();
  } finally {
    await p.evaluate(() => { delete navigator.clipboard; delete document.execCommand; delete window.copied; });
  }
}

async function keyboardAndRendering(p) {
  await selectAgent(p, 'desktop');
  await newChat(p, 'desktop');
  const prompt = p.locator('#prompt');
  await prompt.fill('@home.au');
  await p.locator('#compose-picker [role=option]').filter({hasText:'home.audit'}).waitFor();
  await prompt.press('Enter');
  assert.equal(await prompt.inputValue(), 'home.audit ');
  await prompt.fill('/目标');
  await prompt.press('Enter');
  assert.equal(await p.locator('#goal-toggle').getAttribute('aria-pressed'), 'true');
  await p.locator('#goal-toggle').click();
  await p.keyboard.press('Control+k');
  await p.locator('#quick-query').fill('接入 OI');
  await p.locator('#quick-query').press('Enter');
  await p.getByRole('button', {name:'连接 Loom OI', exact:true}).waitFor();
  await p.locator('#desk-chat').click();
  await p.emulateMedia({reducedMotion:'no-preference'});
  await p.evaluate(() => {
    const animate = Element.prototype.animate;
    window.played = [];
    Element.prototype.animate = function(...args) {
      if (this.matches('.send-plane,.message-user,.message-assistant')) {
        window.played.push(this.matches('.send-plane') ? 'send' : this.matches('.message-user') ? 'user' : 'reply');
      }
      return animate.apply(this, args);
    };
    window.restoreAnimation = () => { Element.prototype.animate = animate; delete window.played; };
  });
  const job=await send(p,'测试表格渲染');
  const firstRun = await waitRun(job.run_id,'completed');
  await p.locator('.message-assistant td strong').getByText('记录',{exact:true}).waitFor();
  assert.equal(await p.locator('.md-code pre code').textContent(),'<b>原文</b>');
  assert.equal(await p.locator('.md-code pre b').count(),0);
  const answer = p.locator('.message-assistant').first();
  const initial = await read('sessions/' + firstRun.session_id + '/context/items');
  await copyFeedback(p, answer, initial.find(item => item.role === 'assistant').content);
  assert.deepEqual(await p.evaluate(() => window.played.slice().sort()), ['reply','send','user']);
  await p.emulateMedia({reducedMotion:'reduce'});
  const later = await send(p, '继续本轮验收');
  await waitRun(later.run_id, 'completed');
  await p.locator('.message-assistant').nth(1).waitFor();
  assert.deepEqual(await p.evaluate(() => window.played.slice().sort()), ['reply','send','user']);
  await p.emulateMedia({reducedMotion:'no-preference'});
  const inspected = p.waitForResponse(r => r.url().endsWith('/api/runs/' + job.run_id));
  await button(answer, '查看本轮').click();
  assert.equal((await (await inspected).json()).id, job.run_id);
  await p.locator('#desk-content .run-usage-details').waitFor();
  await p.locator('#desk-chat').click();
  const created = p.waitForResponse(r => r.request().method()==='POST' && r.url().endsWith('/branches'));
  await button(answer,'从此处分支').click();
  const branch = await (await created).json();
  assert.equal(branch.parent_session_id, firstRun.session_id);
  assert.deepEqual(await read('sessions/' + branch.id + '/context/items'), initial);
  await p.waitForURL(url => url.hash.includes(branch.id));
  await p.locator('#prompt:enabled').waitFor();
  assert.deepEqual(await p.evaluate(() => window.played.slice().sort()), ['reply','send','user'], 'History must not replay arrival animations');
  await p.evaluate(() => { window.restoreAnimation(); delete window.restoreAnimation; });
}

async function catalog(p) {
  await nav(p, 'tools');
  await button(p, '创建独立工具').click();
  await field(p, 'id').fill('browser-check');
  await field(p, 'description').fill('浏览器测试');
  await field(p, 'code').fill('return function(ctx,args) return true end');
  await p.locator('#desk-form summary').filter({hasText: '输入框建议'}).click();
  await field(p, 'suggestion_label').fill('查看工作状态');
  await field(p, 'suggestion_prompt').fill('请检查当前工作状态。');
  await submit(p);
  let entry = (await read('catalog/tools')).find((t) => t.id === 'home.browser-check');
  assert.deepEqual(entry.webui.suggestion, {label: '查看工作状态', prompt: '请检查当前工作状态。'});
  await button(p, '编辑工具').click();
  await p.locator('#desk-form summary').filter({hasText: '输入框建议'}).click();
  await field(p, 'suggestion_label').fill('');
  await field(p, 'suggestion_prompt').fill('');
  await submit(p);
  entry = (await read('catalog/tools')).find((t) => t.id === 'home.browser-check');
  assert.equal(entry.webui?.suggestion, undefined);
  await button(p, '工具集').click();
  await button(p, '创建工具集').click();
  await field(p, 'id').fill('browser-set');
  await field(p, 'members').selectOption('home.browser-check');
  await submit(p);
  const sets = await read('catalog/toolsets');
  assert.deepEqual(sets.find((s) => s.id === 'home.browser-set').members, ['home.browser-check']);

  await nav(p, 'plugins');
  await button(p, '连接 Loom OI').click();
  assert.deepEqual(await p.locator('#desk-form input').evaluateAll(inputs => inputs.map(input => input.name)), ['url']);
  await field(p, 'url').fill('http://127.0.0.1:9');
  await button(p.locator('#desk-dialog'), '连接').click();
  await p.waitForFunction(() => document.querySelector('.desk-form-error')?.textContent.length > 0);
  await button(p.locator('#desk-dialog'), '关闭').click();
  await nav(p, 'oi');
  await p.locator('summary').filter({hasText: '兼容旧版 OIS'}).click();
  await button(p, '使用旧版目录连接').click();
  await field(p, 'instance').fill('test-office');
  await field(p, 'base_url').fill('http://127.0.0.1:9');
  await field(p, 'catalog_service').fill('catalog');
  await field(p, 'catalog_credential_ref').fill('test-catalog');
  await button(p.locator('#desk-dialog'), '连接并发现服务').click();
  await p.locator('.desk-form-error').filter({hasText: /请设置默认调用凭据/}).waitFor();
  await button(p, '添加专用凭据').click();
  await p.getByLabel('Service 名称', {exact: true}).fill('sample');
  await p.getByLabel('凭据引用', {exact: true}).fill('test-consumer');
  await submit(p, '连接并发现服务');
  await p.locator('.oi-notice').filter({hasText: /LOOM_MCP_CREDENTIAL_TEST_CATALOG|暂时无法连接 OIS|Direct MCP connections are retired/}).waitFor();
  assert.equal((await read('settings/test-office')).catalog_service, 'catalog');
  assert.deepEqual((await read('settings/test-office')).service_credentials, {sample: 'test-consumer'});
  assert.equal((await read('plugins/test-office')).enabled, true);

  await nav(p, 'dispatches');
  await button(p, '创建调度').click();
  await field(p, 'id').fill('preview-check');
  await field(p, 'trigger').fill(JSON.stringify({ type: 'schedule', interval_seconds: 120 }));
  await submit(p);
  await button(p, '预览匹配').click();
  await submit(p, '预览');
  await p.locator('summary').filter({ hasText: '预览结果' }).waitFor();
  assert.equal((await read('dispatches/preview-check')).trigger.interval_seconds, 120);

  await nav(p, 'host');
  await button(p, '应用 HOME 配置').click();
  await p.locator('summary').filter({ hasText: '应用 HOME 配置' }).waitFor();
}

async function selfManagement(p) {
  await nav(p, 'agents');
  await row(p, '编辑助手').click();
  const dialog = p.locator('#desk-dialog');
  const discuss = button(p, '与 Agent 讨论');
  const choice = dialog.getByLabel('选择 Agent', {exact:true});
  const subject = dialog.getByLabel('想调整的内容', {exact:true});
  const selfTab = dialog.getByRole('tab',{name:'自我管理'});
  const enabled = dialog.getByLabel('允许 Agent 修改自己的配置');
  // Simulate a Service limited to one operation on one other Agent. All
  // self-management and revocation checks below use the real host endpoint.
  const route = base + '/api/management-candidates?*';
  const priorEvents = await read('events');
  await p.route(route, r => {
    const query = new URL(r.request().url()).searchParams;
    const matches = query.get('action') === 'update_agent' && query.get('agent_id') === 'author' && query.get('field') === 'name';
    return r.fulfill({json:matches ? [{id:'desktop',name:'工作助手'}] : []});
  });
  try {
    await discuss.click();
    await choice.locator('option[value=desktop]').waitFor({state:'attached'});
    assert.equal(await choice.locator('option').count(), 1);
    await subject.selectOption('description');
    await dialog.getByText(/没有具备相应权限/).waitFor();
    assert.ok(await button(dialog, '填写草稿').isDisabled());
    await button(dialog, '取消').click();
    assert.deepEqual(await read('events'), priorEvents);
  } finally {
    await p.unroute(route);
  }
  await discuss.click();
  await dialog.getByText(/没有具备相应权限/).waitFor();
  assert.ok(await button(dialog, '填写草稿').isDisabled());
  await button(dialog, '取消').click();
  await button(p, '编辑 Agent').click();
  await field(p, 'description').fill('从工作台修改描述');
  await selfTab.click();
  assert.ok(!(await enabled.isChecked()));
  await enabled.check();
  const desktop = p.viewportSize();
  await p.setViewportSize({width:390, height:844});
  await assertFitsHorizontally(p, '#desk-dialog', '#desk-form', '.as-nav', '.as-panel:not([hidden])');
  await capture(p, 'agent-settings-self-mobile');
  await p.setViewportSize(desktop);
  const fields = dialog.locator('#as-panel-self .agent-tools-group input[type=checkbox]');
  assert.equal(await fields.count(),10);
  assert.equal(await dialog.locator('#as-panel-self .agent-tools-group input:checked').count(),6);
  for (const box of await fields.all()) {
    if (await box.inputValue() !== 'description') await box.uncheck();
  }
  await capture(p, 'agent-settings-self');
  await submit(p);
  const author = await read('agents/author');
  assert.equal(author.description, '从工作台修改描述');
  assert.deepEqual(author.self_management, {enabled:true, fields:['description']});
  const before = await read('events');
  await discuss.click();
  await dialog.getByText(/没有具备相应权限/).waitFor();
  await subject.selectOption('description');
  await choice.locator('option[value=author]').waitFor({state:'attached'});
  assert.equal(await choice.locator('option').count(),1);
  await submit(p, '填写草稿');
  await p.waitForFunction(() => document.querySelector('#prompt').value.includes('author 的描述'));
  assert.deepEqual(await read('events'),before);
  const r = await send(p, '修改自己的描述为「聊天已更新描述」');
  await waitRun(r.run_id, 'completed');
  const calls = await read('runs/' + r.run_id + '/tool-calls');
  const update = calls.find((call) => call.tool_id === 'self.update');
  assert.equal(update?.status, 'completed');
  await p.locator('#messages').getByText('完成', { exact: true }).waitFor();
  await p.locator('#session-details').click();
  await row(p, r.run_id).click();
  await row(p, update.id).click();
  await p.locator('#desk-content').getByText('self.update', { exact: true }).waitFor();
  await nav(p, 'agents');
  await row(p, '编辑助手').click();
  await p.locator('#desk-content').getByText('聊天已更新描述', { exact: true }).waitFor();
  await discuss.click();
  await subject.selectOption('description');
  await choice.locator('option[value=author]').waitFor({state:'attached'});
  const latest = await read('agents/author');
  const revoked = await p.request.patch(base + '/api/agents/author', {
    headers:{Authorization:'Bearer admin-token'},
    data:{expected_revision:latest.revision,self_management:{enabled:false,fields:['description']}},
  });
  assert.ok(revoked.ok());
  await button(dialog,'填写草稿').click();
  await dialog.getByText(/权限已变化/).waitFor();
  assert.ok(await button(dialog, '填写草稿').isDisabled());
  await button(dialog, '取消').click();
  await p.reload();
  await nav(p, 'agents');
  await row(p, '编辑助手').click();
  await button(p, '编辑 Agent').click();
  await dialog.getByRole('tab', {name:'系统提示词'}).click();
  await field(p, 'system_prompt').fill('只核对发布事项');
  await selfTab.click();
  await enabled.check();
  for (const box of await fields.all()) await box.setChecked(await box.inputValue() === 'instructions.self');
  await submit(p);
  await p.locator('#desk-status').filter({hasText:'指令已保存，将在新运行中生效'}).waitFor();
  await discuss.click();
  await subject.selectOption('instructions.self');
  await choice.locator('option[value=author]').waitFor({state:'attached'});
  await submit(p, '填写草稿');
  const amended = await send(p, '请把先核验实际版本写到自己的指令中');
  await waitRun(amended.run_id, 'completed');
  const changed = await read('agents/author');
  assert.deepEqual(changed.instructions, {owner:'只核对发布事项', self:'先核验实际版本'});
  assert.notEqual(changed.revision, latest.revision);
  const checked = await send(p, '核对下一轮指令');
  await waitRun(checked.run_id, 'completed');
  await p.locator('#messages').getByText('两部分指令均已生效', {exact:true}).waitFor();
}

async function conversation(p) {
  await nav(p, 'agents');
  await row(p, '工作助手').click();
  await button(p, '与 Agent 对话').click();
  await newChat(p, 'desktop');
  await p.locator('#attach-image').click({ trial: true });
  await p
    .locator('#image-picker')
    .setInputFiles({ name: 'fixture.png', mimeType: 'image/png', buffer: Buffer.from(image, 'base64') });
  await p.locator('#compose-chips button').waitFor();
  assert.ok(await p.locator('#send-label').isHidden());
  assert.ok(await p.locator('#send').isDisabled());
  const r = await send(p, '检查图片');
  await waitRun(r.run_id, 'completed');
  await p.locator('#messages').getByText('收到图片', { exact: true }).waitFor();
  const attachment = p.locator('#messages .message-user').filter({hasText:'检查图片'});
  const imagePath = '**/api/attachments/*/content';
  await p.route(imagePath, route => route.fulfill({
    json: {type:'image_url',image_url:{url:'data:image/png;base64,AAAA'}},
  }), {times:1});
  await button(attachment, '查看图片').click();
  await button(attachment, '图片加载失败，点击重试').click();
  await assertDecodedImage(attachment);
  await p.locator('#prompt[placeholder="' + nextMessage + '"]').waitFor();
  assert.equal(await p.locator('#prompt').inputValue(), '');
  await p.locator('#suggested-draft').click();
  await p.waitForFunction(text => document.getElementById('prompt').value === text, nextMessage);
  assert.equal((await read('sessions/' + r.session_id + '/runs')).length, 1);

  await p.locator('#session-details').click();
  await button(p, '预览模型上下文').click();
  await p.locator('summary').filter({ hasText: '预览模型上下文' }).waitFor();
  await button(p, '创建分支').click();
  await submit(p, '创建分支');
  await p.locator('#desk-panel').waitFor({ state: 'hidden' });
  const branch = new URL(p.url()).hash;
  assert.ok(!branch.includes(r.session_id));

  await nav(p, 'runs');
  await row(p, r.run_id).click();
  await row(p, 'fixture').click();
  await p.locator('summary').filter({ hasText: '发送的消息' }).waitFor();
  await nav(p, 'events');
  await p.locator('#desk-content button.desk-row').first().click();
  await p.locator('summary').filter({ hasText: '事件正文' }).waitFor();
}

async function assertDecodedImage(row) {
  const photo = row.locator('img.desk-inline-image');
  await photo.waitFor();
  assert.ok(await photo.evaluate(img => img.complete && img.naturalWidth > 0 && img.naturalHeight > 0));
}

async function imageHistory(p) {
  const headers = {Authorization:'Bearer admin-token'};
  const post = async (path, data) => {
    const response = await p.request.post(base + '/api/' + path, {headers, data});
    assert.ok(response.ok(), path);
    return response.json();
  };
  const session = await post('sessions', {agent_id:'desktop'});
  const event = await post('events', {content:[
    {type:'text', text:'历史图片测试'},
    {type:'attachment', attachment_id:'00000000-0000-4000-8000-000000000001'},
    {type:'image_url', image_url:{url:'data:image/png;base64,' + image}},
    {type:'image_url', image_url:{url:'https://example.invalid/image.png'}},
  ]});
  const delivery = await post('events/' + event.id + '/deliveries', {action:'start_run',target:{session_id:session.id}});
  await waitRun(delivery.run_id, 'completed');
  await p.goto(base + '/webui/#agent=desktop&session=' + session.id);
  const row = p.locator('#messages .message-user').filter({hasText:'历史图片测试'});
  await row.waitFor();
  assert.doesNotMatch(await row.innerText(), /base64|attachment_id|example\.invalid/);
  const previews = button(row, '查看图片');
  assert.equal(await previews.count(), 3);
  await previews.first().click();
  await button(row, '图片不存在或已失效').waitFor();
  await previews.first().click();
  await assertDecodedImage(row);
  await previews.first().click();
  await button(row, '不支持预览此图片').waitFor();
  await p.reload();
  await row.waitFor();
  await previews.nth(1).click();
  await assertDecodedImage(row);
}

async function approvalAndGoal(p) {
  await login(p, 'approve-token');
  assert.equal(await p.locator('#desk-nav [data-section=plugins]').count(), 0);
  await selectAgent(p, 'desktop');
  await newChat(p, 'desktop');
  const r = await send(p, '审批笔记测试');
  await waitRun(r.run_id, 'waiting');
  // An already running Session gets a host update on its next model call.
  await p.locator('#thread-avatar-button').click();
  await p.locator('#desk-dialog').getByRole('tab',{name:'系统提示词'}).click();
  await field(p,'system_prompt').fill('核验审批后的新指令');
  const response = p.waitForResponse(res =>
    res.request().method() === 'PATCH' && res.url() === base + '/api/agents/desktop');
  await submit(p);
  const saved = await response;
  assert.ok(saved.ok());
  const receipt = (await saved.json()).context_refresh;
  assert.deepEqual(receipt.scopes, ['instructions']);
  assert.ok(receipt.run_count >= 1);
  assert.equal((await read('agents/desktop')).context_refresh, undefined);
  assert.equal((await read('runs/' + r.run_id)).status, 'waiting');
  await nav(p, 'runs');
  await row(p, r.run_id).click();
  await row(p, 'home.audit').click();
  await button(p, '批准').click();
  await submit(p, '确认批准');
  await waitRun(r.run_id, 'completed');
  await p.locator('#desk-refresh').click();
  await button(p, '读取结果 1 原文').click();
  const result = p
    .locator('#desk-content details')
    .filter({ has: p.locator('summary', { hasText: '读取结果 1 原文' }) });
  assert.ok((await result.locator('pre').textContent()).includes('note audit row'));
  await button(p, '会话详情').click();
  const notes = await read('sessions/' + r.session_id + '/notes', 'approve-token');
  const note = notes.items[0];
  await p.getByLabel('按笔记描述检索').fill(note.description.slice(0, 5));
  await button(p, '检索').click();
  await row(p, note.note_ref).click();
  await field(p, 'start').fill('2');
  await field(p, 'end').fill('3');
  await submit(p, '读取');
  assert.equal((await p.locator('#note-readout pre').textContent()).trim(), 'note audit row\nnote audit row');

  const calls = await read('runs/' + r.run_id + '/model-calls');
  assert.ok(calls.length >= 2);
  await nav(p, 'runs');
  await row(p, r.run_id).click();
  await row(p, calls.at(-1).id).click();
  await button(p, '追加的系统指令').click();
  await p.locator('#desk-content').getByText('核验审批后的新指令',{exact:true}).waitFor();
  await button(p, '返回对话').click();
  await newChat(p, 'desktop');
  await p.locator('#goal-toggle').click();
  const g = await send(p, '目标验收');
  const run = await waitRun(g.run_id, 'completed');
  assert.equal(run.goal.objective, '目标验收');

  await p.setViewportSize({ width: 390, height: 844 });
  await p.emulateMedia({ reducedMotion: 'reduce' });
  await p.locator('#sidebar-toggle').click();
  await nav(p, 'runs');
  await row(p, g.run_id).click();
  await p.locator('#desk-content').getByText('目标验收', { exact: true }).waitFor();
  assert.equal(await p.locator('#sidebar-toggle').getAttribute('aria-expanded'), 'false');
  assert.ok(await p.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
}

const projects = ['one', 'two'].map(workspace_ref => ({
  instance:'office', host:'mac', workspace_ref, service:'project-' + workspace_ref, actions:['read_file'],
}));

async function firstMessageDefaults(p, id) {
  // Available projects alone do not require a choice before the first message.
  const url = base + '/api/agents/' + id + '/workspaces';
  await p.route(url, route => route.fulfill({json:projects}));
  try {
    await p.goto(base + '/webui/#agent=' + id);
    await p.locator('#prompt:enabled').waitFor();
    const created = p.waitForResponse(isSessionCreation);
    const sent = await send(p, '整理本次发布的交接事项');
    const response = await created;
    assertInheritsResources(response.request(), id);
    assert.equal((await response.json()).id, sent.session_id);
    assert.ok(await p.locator('#new-session-dialog').isHidden());
    await waitRun(sent.run_id, 'completed');
    assert.equal((await read('sessions?agent_id=' + id)).length, 1);
  } finally {
    await p.unroute(url);
  }
}

async function firstMessageWorkspace(p, id) {
  // The empty Agent can acquire workspaces after its sidebar has already loaded.
  const url = base + '/api/agents/' + id + '/workspaces';
  const named = {...projects[0], host:'studio-windows', workspace_ref:'studio-windows'};
  let available = [...projects, named];
  await p.route(url, route => route.fulfill({json:available}));
  try {
    const draft = '确认项目二的工作区';
    const prompt = p.locator('#prompt');
    const picker = p.locator('#workspace-select');
    const dialog = p.locator('#new-session-dialog');
    await prompt.fill(draft);
    await picker.click();
    await p.locator('#new-session-create:enabled').waitFor();
    assert.deepEqual(await p.locator('#new-session-workspace .ws-choice strong').allTextContents(),
      ['mac / one', 'mac / two', 'studio-windows']);
    await p.keyboard.press('Escape');
    await dialog.waitFor({state:'hidden'});
    assert.equal(await prompt.inputValue(), draft);
    assert.equal((await read('sessions?agent_id=' + id)).length, 0);

    await picker.click();
    await p.locator('#new-session-workspace').getByLabel(/mac \/ two/).check();
    await p.locator('#new-session-create').click();
    await dialog.waitFor({state:'hidden'});
    await p.locator('#workspace-names').filter({hasText:'mac / two'}).waitFor();
    assert.equal((await read('sessions?agent_id=' + id)).length, 0);
    const created = p.waitForResponse(isSessionCreation);
    await p.locator('#send').click();
    const response = await created;
    const body = response.request().postDataJSON();
    assert.equal(body.agent_id, id);
    assert.deepEqual(body.workspaces, [{instance:'office', workspace_ref:'two'}]);
    assert.deepEqual(body.services, []);
    // Only discovery was mocked. The real API must still reject an ungranted workspace.
    assert.equal(response.status(), 403);
    await p.locator('#status').filter({hasText:'创建会话失败'}).waitFor();
    assert.equal((await read('sessions?agent_id=' + id)).length, 0);
    assert.equal(await prompt.inputValue(), draft);

    // A draft selection must be rechecked on send. Cancelling recovery keeps the draft.
    available = [projects[0]];
    await p.locator('#send').click();
    await dialog.locator('.ws-unavailable').filter({hasText:'office / two'}).waitFor();
    assert.ok(await p.locator('#new-session-create').isDisabled());
    assert.ok(!await dialog.getByLabel(/mac \/ one/).isChecked());
    await p.locator('#new-session-cancel').click();
    await dialog.waitFor({state:'hidden'});
    assert.equal(await prompt.inputValue(), draft);
    assert.equal((await read('sessions?agent_id=' + id)).length, 0);

    // Explicitly clearing a draft is different from inheriting the Agent defaults.
    await picker.click();
    await button(dialog, '全部清空').click();
    await p.locator('#new-session-create').click();
    await dialog.waitFor({state:'hidden'});
    await p.locator('#workspace-projects').waitFor({state:'hidden'});
    const cleared = p.waitForResponse(isSessionCreation);
    const delivered = p.waitForResponse(r => r.request().method() === 'POST' && r.url().endsWith('/deliveries'));
    await p.locator('#send').click();
    const empty = await cleared;
    assert.ok(empty.ok());
    assert.deepEqual(empty.request().postDataJSON().workspaces, []);
    assert.deepEqual(empty.request().postDataJSON().services, []);
    const receipt = await (await delivered).json();
    assert.equal(receipt.session_id, (await empty.json()).id);
    assert.ok(await dialog.isHidden());
    await waitRun(receipt.run_id, 'completed');
    await p.locator('#messages .message-user').filter({hasText:draft}).waitFor();
    assert.equal((await read('sessions?agent_id=' + id)).length, 1);
  } finally {
    await p.unroute(url);
  }
}

async function checkAppearance(scope, animal, style) {
  const key = 'thread-' + animal + '-' + style;
  const art = scope.locator('.appearance-card img');
  const preview = scope.locator('.appearance-identity .agent-avatar img');
  assert.equal(await art.getAttribute('src'), 'thread-' + animal + '-full.webp');
  assert.equal(await preview.getAttribute('src'), key + '.webp');
  assert.equal(await scope.locator('input[name=portrait]:checked').inputValue(), key);
  for (const image of [art, preview]) {
    await image.evaluate(img => img.decode());
    assert.ok(await image.isVisible());
  }
  const options = scope.locator('.appearance-layout [role=radiogroup] img');
  assert.equal(await options.count(), 8);
  await options.evaluateAll(images => Promise.all(images.map(img => img.decode())));
  assert.ok(await scope.locator('.appearance-layout').evaluate(el => el.scrollWidth <= el.clientWidth));
}

async function managementAppearance(p) {
  await p.setViewportSize({width:390, height:844});
  await nav(p, 'agents');
  await button(p.locator('#desk-content'), '创建 Agent').click();
  const dialog = p.locator('#desk-dialog');
  await field(p,'id').fill('thread-preview');
  await field(p,'name').fill('线条系列');
  await dialog.getByRole('radio', {name:/线条狮子 · 豆豆眼/}).check();
  assert.ok(await dialog.locator('.appearance-layout').evaluate(el => el.scrollWidth <= el.clientWidth));
  await dialog.locator('.appearance-card img[src="thread-lion-full.webp"]').evaluate(img => img.decode());
  await submit(p);
  assert.deepEqual((await read('agents/thread-preview')).webui.avatar, {preset:'thread-lion-bean'});
}

async function sidebarCreation(p) {
  const original = await newChat(p, 'desktop');
  const draft = '工作助手的草稿，暂时别发送';
  const prompt = p.locator('#prompt');
  await prompt.fill(draft);
  const before = await read('agents');
  const name = p.locator('#new-agent-name');
  await p.locator('#new-agent').click();
  await name.fill('取消创建');
  await p.locator('#new-agent-dialog input[value="thread-lion-bean"]').check();
  await checkAppearance(p.locator('#new-agent-dialog'), 'lion', 'bean');
  await p.locator('#new-agent-cancel').click();
  await name.waitFor({state:'hidden'});
  assert.equal((await read('agents')).length, before.length);
  assert.equal(new URLSearchParams(new URL(p.url()).hash.slice(1)).get('session'), original.id);
  assert.equal(await prompt.inputValue(), draft);

  await p.setViewportSize({width:390, height:844});
  await openRail(p);
  assert.equal(await agentRow(p, 'monitor').getAttribute('aria-current'), null);
  assert.equal(await newChatButton(p, 'monitor').getAttribute('aria-label'), '为 巡检助手 新建会话');
  const priorCount = (await read('sessions?agent_id=monitor')).length;
  const currentURL = p.url();
  const optionsURL = base + '/api/agents/monitor/workspaces';
  const targetURL = base + '/api/agents/monitor';
  const target = before.find(a => a.id === 'monitor');
  await p.route(targetURL, route => route.fulfill({json:{
    ...target, default_workspaces:[{instance:'office', workspace_ref:'one'}],
  }}));
  let attempts = 0;
  let available = projects;
  await p.route(optionsURL, route => route.fulfill(++attempts === 1 ? {status:503, json:{}} :
    {json:available}));
  try {
    await clickNewChat(p, 'monitor');
    await p.locator('#new-session-retry').waitFor();
    assert.ok(await p.locator('#new-session-create').isDisabled());
    assert.match(await p.locator('#new-session-agent').innerText(), /巡检助手/);
    await p.locator('#new-session-retry').click();
    await p.locator('#new-session-create:enabled').waitFor();
    assert.ok(await p.locator('#new-session-workspace').getByLabel(/mac \/ one/).isChecked());
    assert.equal(await p.locator('#new-session-workspace .ws-default').innerText(), '默认');
    await p.locator('#new-session-workspace').getByLabel(/mac \/ two/).check();
    assert.equal(await p.locator('#new-session-workspace input:checked').count(), 2);
    assert.equal(attempts, 2);
    await capture(p, 'new-session-mobile');
    await p.locator('#new-session-cancel').click();
    await p.locator('#new-session-dialog').waitFor({state:'hidden'});
    assert.equal(p.url(), currentURL);
    assert.equal(await prompt.inputValue(), draft);
    assert.equal(await agentRow(p, 'desktop').getAttribute('aria-current'), 'true');
    assert.equal((await read('sessions?agent_id=monitor')).length, priorCount);
    // A missing default must not silently bind the only other project.
    available = [projects[1]];
    await clickNewChat(p, 'monitor');
    await p.locator('#new-session-workspace .ws-unavailable').waitFor();
    assert.ok(await p.locator('#new-session-workspace .ws-unavailable input').isChecked());
    assert.ok(!await p.locator('#new-session-workspace').getByLabel(/mac \/ two/).isChecked());
    assert.ok(await p.locator('#new-session-create').isDisabled());
    await button(p, '全部清空').click();
    assert.ok(await p.locator('#new-session-create').isEnabled());
    await p.locator('#new-session-cancel').click();
    await p.locator('#new-session-dialog').waitFor({state:'hidden'});
    assert.equal(p.url(), currentURL);
    assert.equal(await prompt.inputValue(), draft);
    assert.equal((await read('sessions?agent_id=monitor')).length, priorCount);

    // Confirming the offered projects without changes still inherits the defaults.
    available = projects;
    await newChat(p, 'monitor', {chooseWorkspace:true});
  } finally {
    await p.unroute(optionsURL);
    await p.unroute(targetURL);
  }
  assert.equal((await read('sessions?agent_id=monitor')).length, priorCount + 1);
  assert.equal(await agentRow(p, 'monitor').getAttribute('aria-current'), 'true');
  assert.equal(await p.locator('#sidebar-toggle').getAttribute('aria-expanded'), 'false');
  assert.equal(await prompt.inputValue(), '');
  await p.setViewportSize({width:1440, height:900});
  await p.goBack();
  await p.waitForURL(url => new URLSearchParams(url.hash.slice(1)).get('session') === original.id);
  await p.locator('#prompt:enabled').waitFor();
  await p.waitForFunction(text => document.querySelector('#prompt').value === text, draft);
  assert.equal(await prompt.inputValue(), draft);

  await p.locator('#new-agent').click();
  await name.fill('发布记录助手');
  const dialog = p.locator('#new-agent-dialog');
  const portrait = preset => dialog.locator('input[type=radio][name=portrait][value="' + preset + '"]');
  assert.equal(await dialog.locator('input[type=radio][name=portrait]').count(), 8);
  await checkAppearance(dialog, 'cat', 'anime');
  for (const animal of ['cat', 'dog', 'sheep', 'lion']) {
    for (const style of ['anime', 'bean']) {
      await portrait('thread-' + animal + '-' + style).check();
      await checkAppearance(dialog, animal, style);
    }
  }
  await portrait('thread-dog-anime').check();
  await checkAppearance(dialog, 'dog', 'anime');
  await dialog.getByLabel('创建后设置工作区与服务').check();
  await capture(p, 'new-agent');
  const created = p.waitForResponse(r => r.request().method() === 'POST' && r.url() === base + '/api/agents');
  await p.locator('#new-agent-submit').click();
  const response = await created;
  assert.ok(response.ok());
  const agent = await response.json();
  await name.waitFor({state:'hidden'});
  await p.waitForURL(url => new URLSearchParams(url.hash.slice(1)).get('agent') === agent.id);
  assert.equal(agent.name, '发布记录助手');
  assert.deepEqual(agent.webui.avatar, {preset:'thread-dog-anime'});
  const agentScope = p.locator('#desk-dialog');
  await agentScope.getByRole('heading',{name:'Agent 设置 · 发布记录助手'}).waitFor();
  await agentScope.getByLabel('允许使用的工作区').selectOption('none');
  await agentScope.getByRole('button',{name:'保存',exact:true}).click();
  await agentScope.waitFor({state:'hidden'});
  assert.equal((await read('agents/' + agent.id)).workspace_policy,'none');
  assert.equal((await read('sessions?agent_id=' + agent.id)).length,0);
  assert.equal((await read('agents')).length, before.length + 1);
  assert.equal(await agentRow(p, agent.id).getAttribute('aria-current'), 'true');
  assert.equal(await prompt.inputValue(), '');
  const checkAvatar = async preset => {
    await p.locator('#prompt:enabled').waitFor();
    await agentRow(p, agent.id).locator('.agent-avatar[data-portrait="' + preset + '"]').waitFor();
    await p.locator('#thread-agent-avatar[data-portrait="' + preset + '"]').waitFor();
    assert.equal(await p.locator('#thread-agent-name').textContent(), agent.name);
  };
  await checkAvatar('thread-dog-anime');
  await p.reload();
  await checkAvatar('thread-dog-anime');

  const openSettings = async () => {
    await p.locator('#thread-avatar-button').click();
    await agentScope.waitFor({state:'visible'});
  };
  const tab = name => agentScope.getByRole('tab',{name,exact:true}).click();
  const sync = agentScope.getByRole('checkbox',{name:'同步到进行中的运行'});
  const editPortrait = preset => agentScope.locator('input[name=portrait][value="' + preset + '"]');
  const unsent = '调整 Agent 设置时保留这条草稿';
  const saveSettings = async () => {
    const updated = p.waitForResponse(r =>
      r.request().method() === 'PATCH' && r.url() === base + '/api/agents/' + agent.id);
    await submit(p);
    const result = await updated;
    assert.ok(result.ok());
    assert.equal(await prompt.inputValue(), unsent);
    return result.request().postDataJSON();
  };
  await prompt.fill(unsent);
  await openSettings();
  await field(p, 'name').waitFor();
  await checkAppearance(agentScope, 'dog', 'anime');
  await capture(p, 'agent-settings-profile');
  assert.ok(await editPortrait('thread-dog-anime').isChecked());
  await editPortrait('thread-sheep-bean').check();
  await checkAppearance(agentScope, 'sheep', 'bean');
  await tab('系统提示词');
  await field(p,'system_prompt').fill('这次编辑不保存');
  await button(agentScope,'取消').click();
  await agentScope.waitFor({state:'hidden'});
  await checkAvatar('thread-dog-anime');
  assert.equal(await prompt.inputValue(), unsent);
  assert.deepEqual((await read('agents/' + agent.id)).webui.avatar, {preset:'thread-dog-anime'});

  await openSettings();
  await editPortrait('thread-sheep-bean').check();
  await tab('系统提示词');
  assert.equal(await field(p,'system_prompt').inputValue(),agent.instructions.owner ?? '');
  assert.ok(await sync.isChecked());
  await sync.uncheck();
  await tab('工作区与服务');
  await agentScope.getByLabel('允许使用的工作区').waitFor();
  const avatarPatch = await saveSettings();
  assert.deepEqual(Object.keys(avatarPatch).sort(),['expected_revision','webui']);
  await checkAvatar('thread-sheep-bean');
  const saved = await read('agents/' + agent.id);
  assert.deepEqual(saved.webui.avatar, {preset:'thread-sheep-bean'});
  assert.equal(saved.name, agent.name);

  const firstPrompt = '请按时间整理发布记录。';
  await openSettings();
  await field(p,'name').fill('版本记录助手');
  await tab('系统提示词');
  assert.ok(await sync.isChecked());
  await field(p,'system_prompt').fill(firstPrompt);
  await tab('模型与运行');
  await field(p,'model').selectOption('stream');
  await field(p,'fallbacks').fill('fixture');
  await field(p,'max_rounds').fill('0');
  await tab('工具管理');
  const searchTools = agentScope.getByRole('searchbox',{name:'搜索工具集和工具'});
  await searchTools.waitFor();
  await agentScope.getByText(/工具和 Skill.*refresh_context/).waitFor();
  await capture(p, 'agent-settings-tools');
  await searchTools.fill('sessions.history');
  await agentScope.getByLabel('工具 · sessions.history',{exact:true}).check();
  await button(agentScope,'已绑定').click();
  assert.ok(await agentScope.getByLabel('工具 · sessions.history',{exact:true}).isChecked());
  await button(agentScope,'保存').click();
  await agentScope.getByText(/运行轮数上限请填写正整数/).waitFor();
  await field(p,'max_rounds').fill('12');
  const patch = await saveSettings();
  assert.deepEqual(Object.keys(patch).sort(),['expected_revision','instructions','max_rounds','model','name','refresh_context','tools']);
  assert.deepEqual(patch.instructions,{owner:firstPrompt});
  assert.deepEqual(patch.refresh_context,{scopes:['instructions']});
  const edited = await read('agents/' + agent.id);
  assert.equal(edited.refresh_context,undefined);
  assert.equal(edited.context_refresh,undefined);
  assert.equal(edited.name,'版本记录助手');
  assert.equal(edited.system_prompt,firstPrompt);
  assert.equal(edited.workspace_policy,'none');
  assert.equal(edited.model.default,'stream');
  assert.deepEqual(edited.model.fallbacks,['fixture']);
  assert.equal(edited.max_rounds,12);
  assert.ok(edited.tools.some(t => t.tool === 'sessions.history'));
  agent.name = edited.name;
  await checkAvatar('thread-sheep-bean');

  await openSettings();
  await tab('系统提示词');
  await button(agentScope,'留空').click();
  await sync.uncheck();
  const deferred = await saveSettings();
  assert.equal(deferred.instructions.owner,'');
  assert.equal(deferred.refresh_context,undefined);
  await openSettings();
  await tab('系统提示词');
  await agentScope.locator('.as-history summary').click();
  await agentScope.getByLabel('提示词版本').selectOption('1');
  await agentScope.locator('.as-history pre').filter({hasText:firstPrompt}).waitFor();
  await capture(p, 'agent-settings-prompt');
  await button(agentScope,'载入编辑框').click();
  assert.equal(await field(p,'system_prompt').inputValue(),firstPrompt);
  assert.equal((await read('agents/' + agent.id)).system_prompt,'');
  assert.equal((await saveSettings()).instructions.owner,firstPrompt);
  await openSettings();
  await tab('系统提示词');
  await button(agentScope,'恢复默认').click();
  assert.equal((await saveSettings()).instructions.owner,null);
  assert.equal((await read('agents/' + agent.id)).instructions.owner ?? null,null);
  await openSettings();
  await tab('系统提示词');
  await field(p,'system_prompt').fill('只处理批准的任务');
  await field(p,'self_prompt').fill('先查看任务的最新进展');
  assert.deepEqual((await saveSettings()).instructions,{owner:'只处理批准的任务',self:'先查看任务的最新进展'});
  await openSettings();
  await tab('系统提示词');
  assert.equal(await field(p,'system_prompt').inputValue(), '只处理批准的任务');
  assert.equal(await field(p,'self_prompt').inputValue(), '先查看任务的最新进展');
  await field(p,'self_prompt').fill('先核验修订');
  const selfPatch = await saveSettings();
  assert.deepEqual(selfPatch.instructions,{self:'先核验修订'});
  assert.deepEqual(selfPatch.refresh_context,{scopes:['instructions']});
  const latest = await read('agents/' + agent.id);
  assert.equal(latest.instructions.owner,'只处理批准的任务');
  assert.equal(latest.instructions.self,'先核验修订');
  // Saving a stale draft must not overwrite another client's changes.
  await openSettings();
  await field(p,'name').fill('本页未保存的名字');
  const concurrent = await p.request.patch(base + '/api/agents/' + agent.id, {
    headers:{Authorization:'Bearer admin-token'}, data:{expected_revision:latest.revision,description:'另一页保存的描述'},
  });
  assert.ok(concurrent.ok());
  await button(agentScope,'保存').click();
  await agentScope.getByText(/Agent 已在别处更新/).waitFor();
  assert.equal(await field(p,'name').inputValue(), '本页未保存的名字');
  assert.equal((await read('agents/' + agent.id)).description,'另一页保存的描述');
  await button(agentScope,'取消').click();
  await p.setViewportSize({width:390,height:844});
  await openSettings();
  await checkAppearance(agentScope, 'sheep', 'bean');
  assert.ok(await agentScope.locator('.as-nav').evaluate(el => el.scrollWidth <= el.clientWidth));
  await capture(p, 'agent-settings-profile-mobile');
  await tab('系统提示词');
  assert.ok(await sync.isChecked());
  await assertFitsHorizontally(p, '#as-panel-prompt', '.as-prompt');
  await capture(p, 'agent-settings-prompt-mobile');
  await tab('自我管理');
  await agentScope.getByLabel('允许 Agent 修改自己的配置').check();
  assert.ok(await agentScope.locator('#as-panel-self').evaluate(el => el.scrollWidth <= el.clientWidth));
  await capture(p, 'agent-settings-self-mobile');
  await tab('工具管理');
  await searchTools.waitFor();
  assert.ok(await agentScope.locator('#as-panel-tools').evaluate(el => el.scrollWidth <= el.clientWidth));
  await capture(p, 'agent-settings-tools-mobile');
  await button(agentScope,'取消').click();
  await p.setViewportSize({width:1440,height:900});
  await p.reload();
  await checkAvatar('thread-sheep-bean');
  console.log('PASS Agent settings, minimal patch, opt-in/out instruction refresh, tools, prompt history, blank and default prompts');
  await firstMessageWorkspace(p, agent.id);
}

async function inaccessibleLinks(p) {
  const headers = {Authorization:'Bearer other-token'};
  const agent = await p.request.post(base + '/api/agents', {headers, data:{id:'private-ops'}});
  assert.ok(agent.ok());
  const session = await p.request.post(base + '/api/sessions', {headers, data:{agent_id:'private-ops'}});
  assert.ok(session.ok());
  const foreign = await session.json();
  await p.setViewportSize({width:1440, height:900});
  await login(p, 'user-token');
  for (const [link, notice] of [
    ['view=plugins', /管理员身份/],
    ['view=workspaces', /管理员身份/],
    ['agent=private-ops', /无法打开指定的 Agent/],
    ['agent=desktop&session=' + foreign.id, /无法打开指定的会话/],
  ]) {
    await p.goto(base + '/webui/#' + link);
    await p.waitForURL(url => url.hash === '#view=overview');
    await p.locator('#desk-status').filter({hasText:notice}).waitFor();
    assert.equal(await p.locator('#prompt').isVisible(), false);
  }
}

(async () => {
  assert.ok(base, 'Launch with workbench_e2e.py');
  const browser = await chromium.launch({ executablePath: process.env.LOOM_BROWSER_EXECUTABLE || undefined });
  try {
    const p = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    p.setDefaultTimeout(12000);
    const errors = [];
    p.on('pageerror', (err) => errors.push(err.message));
    await login(p, 'user-token');
    await p.locator('#prompt').waitFor();
    assert.ok(await p.locator('#desk-panel').isHidden());
    assert.ok(await p.locator('#desk-nav').isHidden());
    await agentRow(p, 'desktop').waitFor();
    assert.equal(await p.locator('#desk-nav [data-section=plugins]').count(), 0);
    const ownScope = p.locator('#desk-dialog');
    const ownSettings = p.locator('.agent-heading:has(.agent-row[data-agent-id="desktop"]) .agent-access');
    await ownSettings.click();
    await ownScope.getByRole('tab',{name:'工具管理'}).click();
    const audit = ownScope.getByLabel('工具 · home.audit',{exact:true});
    await audit.waitFor();
    assert.equal(await ownScope.locator('.agent-tool-option[data-id="loom.self"],.agent-tool-option[data-id="self.get"]').count(), 0);
    await audit.uncheck();
    await submit(p);
    assert.ok(!(await read('agents/desktop/tools','user-token')).some(t => t.id === 'home.audit'));
    await ownSettings.click();
    await ownScope.getByRole('tab',{name:'工具管理'}).click();
    await audit.check();
    await submit(p);
    assert.ok((await read('agents/desktop/tools','user-token')).some(t => t.id === 'home.audit'));
    await ownSettings.click();
    await ownScope.getByRole('tab',{name:'工具管理'}).click();
    await button(ownScope,'已生效').click();
    await ownScope.locator('.agent-tool-option[data-id="self.get"]').waitFor();
    assert.equal(await ownScope.locator('.agent-tool-option[data-id="self.update"]').count(), 0);
    await ownScope.getByRole('tab',{name:'工作区与服务'}).click();
    await ownScope.getByText(/可用范围由管理员设置/).waitFor();
    assert.ok(await ownScope.getByLabel('允许使用的工作区').isDisabled());
    assert.equal(await ownScope.locator('.ws-permission').getByLabel('允许').filter({visible:true}).evaluateAll(
      boxes => boxes.every(box => box.disabled)), true);
    await ownScope.getByRole('button',{name:'取消',exact:true}).click();
    await pluginSuggestion(p);
    console.log('PASS Lua plugin Toolset exposes a plain-text draft only to the authorized Agent and expires on disable');
    await login(p, 'admin-token');
    await consoleWorkflow(p);
    console.log('PASS console overview, Run drill-down, mobile management, and conversation draft across a live stream');
    await keyboardAndRendering(p);
    console.log('PASS keyboard navigation, scoped tools, slash actions and Markdown');
    await usageFigures(p);
    console.log('PASS two-run session usage, speed, cache, mobile and reload');
    await catalog(p);
    console.log('PASS catalog, installed packages, scheduling, HOME');
    await selfManagement(p);
    console.log('PASS authorized self.update, scoped discussion drafts, revocation and traced chat ToolCall');
    await conversation(p);
    console.log('PASS attachment, suggestion, branch, context, ModelCall and Event');
    await imageHistory(p);
    console.log('PASS attachment decode retry and mixed image history across reload');
    await approvalAndGoal(p);
    console.log('PASS approval, result original, Note line range, Goal and mobile navigation');
    await p.setViewportSize({width:1440, height:900});
    await sessionControls(p);
    console.log('PASS empty Run, idempotent recovery from a lost acknowledgement and Stop with a preserved draft');
    await sidebarCreation(p);
    console.log('PASS Agent portraits, mobile workspace selection, retry, cancellation, first send and draft isolation');
    await managementAppearance(p);
    console.log('PASS Agent creation from management with a matching full-body portrait');
    await firstMessageDefaults(p, 'thread-preview');
    console.log('PASS first message inherits Agent defaults without prompting for available projects');
    await inaccessibleLinks(p);
    console.log('PASS restricted management, Agent and Session links return to overview');
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
  }
})().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
