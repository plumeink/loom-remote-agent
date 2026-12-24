'use strict';
// Exercise the bundled WebUI against an isolated, mutable two-project OI catalog.
// Run with node tests/workspace_browser.cjs. Uses the same Playwright env as workbench_e2e.py.
const assert = require('node:assert/strict');
const path = require('node:path');
const { chromium } = require(process.env.LOOM_PLAYWRIGHT_MODULE || 'playwright');
const { assertCenteredRow, assertFitsHorizontally } = require('./browser_layout.cjs');
const assets = path.join(__dirname, '../src/catalog/bundled/webui');
const base = 'http://127.0.0.1:7360';
const actions = ['list_workspaces','get_workspace','list_available_apps','create_workspace',
  'update_workspace','start_workspace','stop_workspace','delete_workspace'];
const app = (host,name) => ({instance:'office',app:name,name,host,kind:'app',ready:true,
  ref:host + '-' + name, target:host + '/' + name, whole:true,
  actions:['list_files','read_file'].map(id=>({id:name+'-'+id,name:id}))});
let instances = [app('mac-a','docs'), app('mac-b','docs'), app('mac-a','search'), app('mac-b','apps')];
const ref = workspace_ref => ({instance:'office',workspace_ref});
const initial = {workspace_id:'alpha',name:'Loom One',environment:'code',directory:'one',
  apps:['filesystem'],alias:'one',status:'ready',revision:'r1'};
const agent = {owner:'qa',name:'工作助手',id:'desktop',revision:1,
  grants:{toolsets:['other']},
  tools:[{toolset:'other'}],allowed_selection:[{ref:'alpha'}], default_selection:[{ref:'alpha'}]};
const settings = {auto_workspaces:false,revision:'r3',admitted_workspaces:['alpha']};
const manager = {instance:'office',instance_ref:'manager',host:'mac',ready:true,actions};
let projects = [initial], session, lastPreview;
const requests = [], errors = [];
function catalog() {
  return projects.filter(p => p.status === 'ready').map(p => ({
    ...ref(p.workspace_id), ...p, host:'mac', ready:true,instance_ref:'project-' + p.alias,
    admitted:settings.admitted_workspaces.includes(p.workspace_id),
    actions:['read_file'],sessions:session ? [session] : [],
  }));
}
async function serve(route) {
  const request = route.request(), pathname = new URL(request.url()).pathname;
  if (pathname.startsWith('/webui/')) {
    const file = pathname.slice('/webui/'.length) || 'index.html';
    if (!/^(?:fonts\/)?[\w-][\w.-]*$/.test(file)) return route.fulfill({status:404});
    return route.fulfill({path:path.join(assets,file)});
  }
  const dest = pathname.slice('/api/'.length);
  const body = request.postDataJSON();
  const respond = json => route.fulfill({json});
  if (dest === 'workspace-managers') return respond([{...manager, projects:catalog()}]);
  if (dest.startsWith('workspace-managers/office/manager/')) {
    const action = dest.split('/').pop();
    requests.push({action,body});
    if (action === 'list_workspaces') return respond({workspaces:projects});
    if (action === 'list_available_apps') return respond({environments:[{id:'code', name:'项目目录'}],
      apps:['filesystem','shell','skills'].map(code => ({code,version:'1.0',actions:['run']}))});
    if (action === 'create_workspace') {
      // The caller may not know whether the first request was accepted.
      if (requests.filter(r => r.action === action).length === 1)
        return route.fulfill({status:504,json:{error:'回执超时'}});
      projects.push({...body,workspace_id:'beta',status:'ready',revision:'r2'});
      return respond(projects[1]);
    }
    const p = projects.find(p => p.workspace_id === body.workspace_id);
    if (action === 'update_workspace') Object.assign(p, body.changes);
    if (action === 'stop_workspace') p.status = 'stopped';
    if (action === 'start_workspace') p.status = 'ready';
    if (action === 'delete_workspace') projects = projects.filter(x => x !== p);
    return respond(p);
  }
  if (dest === 'webui/session') return respond({session:'qa'});
  if (dest === 'identity') return respond({owner:'qa',admin:true});
  if (dest === 'openapi.json') return respond({paths:{}});
  if (dest === 'agents') return respond([agent]);
  if (dest === 'agents/desktop') {
    if (request.method() === 'PATCH') Object.assign(agent, body);
    return respond(agent);
  }
  if (dest === 'settings/office') {
    if (request.method() === 'PATCH') {
      requests.push({action:'admit',body});
      settings.admitted_workspaces = body.admitted_workspaces;
    }
    return respond(settings);
  }
  if (dest === 'agents/desktop/capabilities') {
    const all = new URL(request.url()).searchParams.get('all') === 'true';
    const options = catalog().filter(p => p.admitted).map(p => ({...p,
      ref:p.workspace_ref, kind:'workspace', app:'workspace', whole:true, target:p.host + '/' + p.alias,
      actions:p.actions.map(name => ({id:p.alias + '-' + name,name}))})).concat(instances);
    return respond(options.filter(row => all || agent.allowed_selection.some(i=>i.ref === row.ref)));
  }
  if (dest === 'agents/desktop/tools/preview') {lastPreview = body;return respond([]);}
  if (dest === 'catalog/toolsets') return respond([{id:'loom.daily', source:'builtin', members:['read_note']}]);
  if (dest === 'catalog/tools') return respond([{id:'read_note', source:'builtin', description:'读取会话笔记'}]);
  if (dest === 'sessions' && request.method() === 'POST') {
    requests.push({action:'create_session',body});
    session = {...body,owner:'qa',revision:1,selection:body.selection ?? agent.default_selection};
    return respond(session);
  }
  if (dest === 'sessions') return respond(session ? [session] : []);
  if (session && dest === 'sessions/' + session.id) {
    if (request.method() === 'PATCH') {
      requests.push({action:'patch_session',body});
      Object.assign(session,body);
    }
    return respond(session);
  }
  return respond([]);
}

async function test(p) {
  const dialog = p.locator('#desk-dialog');
  const button = (text, area=p) => area.getByRole('button',{name:text,exact:true});
  const field = name => dialog.locator('[name="' + name + '"]');
  const card = p.locator('[data-workspace=beta]');
  const capture = async name => {
    if (process.env.LOOM_WORKBENCH_SCREENSHOTS)
      await p.screenshot({animations:'disabled',path:path.join(process.env.LOOM_WORKBENCH_SCREENSHOTS,name + '.png')});
  };
  await p.route('**/*',serve);
  await p.goto(base + '/webui/#view=workspaces');
  await button('新建工作区').click();
  await field('name').fill('Loom OI');
  await field('alias').fill('oi');
  await field('directory').fill('oi');
  await dialog.getByLabel(/filesystem/).check();
  await dialog.getByLabel(/shell/).check();
  await assertFitsHorizontally(p, '#desk-dialog', '#desk-form');
  await assertCenteredRow(p, '#desk-dialog .desk-dialog-head', ['h2', 'button']);
  await capture('create-project');
  await button('创建',dialog).click();
  await dialog.getByText(/回执超时/).waitFor();
  await button('创建',dialog).click();
  await card.waitFor();
  await capture('projects');
  const writes = requests.filter(r => r.action === 'create_workspace');
  assert.equal(writes.length,2);
  assert.ok(writes[0].body._request_id);
  assert.deepEqual(writes[0].body,writes[1].body);
  assert.deepEqual(writes[1].body.apps,['filesystem','shell']);
  await button('接入工作区',card).click();
  await button('接入工作区',card).waitFor({state:'detached'});
  assert.deepEqual(requests.find(r=>r.action === 'admit').body, {
    expected_revision:'r3',admitted_workspaces:['alpha','beta'],
  });
  await button('编辑',card).click();
  await dialog.getByLabel(/skills/).check();
  await button('保存',dialog).click();
  await card.getByText(/skills/).waitFor();
  assert.deepEqual(requests.find(r => r.action === 'update_workspace').body.changes,
    {apps:['filesystem','shell','skills']});
  assert.equal(requests.find(r => r.action === 'update_workspace').body.revision,'r2');
  await button('停止',card).click();
  await button('停止工作区',dialog).click();
  await button('启动',card).click();
  await button('停止',card).waitFor();

  await p.locator('#desk-nav [data-section=agents]').click();
  await p.locator('button.desk-row').filter({hasText:'工作助手'}).click();
  await button('外部能力').click();
  const permission = key => dialog.locator('.cap-row[data-ref="' + key + '"] > .cap-line');
  const box = (key,col='allow') => permission(key).locator('input[data-col=' + col + ']');
  assert.ok(await box('alpha','default').isChecked());
  for (const key of ['beta','mac-a-docs','mac-a-search','mac-b-apps']) {
    await box(key).click();
    if (key !== 'mac-b-apps') await box(key,'default').click();
  }
  await button('按设备',dialog).click();
  assert.ok(await box('mac-a-docs','default').isChecked());
  assert.ok(!await box('mac-b-docs').isChecked());
  await dialog.locator('.cap-search').fill('read_file');
  const partial = dialog.locator('.cap-row[data-ref=mac-a-docs] [data-action=read_file] input[data-col=allow]');
  await partial.click();
  await partial.click();
  assert.ok(await box('mac-a-docs').evaluate(b => b.indeterminate));
  await dialog.locator('.cap-search').fill('');
  await capture('agent-workspaces');
  await button('保存',dialog).click();
  await dialog.waitFor({state:'hidden'});
  const projectsSelected = [{ref:'alpha'},{ref:'beta'}];
  assert.deepEqual(agent.allowed_selection,[...projectsSelected,
    {ref:'mac-a-docs',actions:['docs-list_files','docs-read_file']},{ref:'mac-a-search'},{ref:'mac-b-apps'}]);
  assert.deepEqual(agent.default_selection,[...projectsSelected,
    {ref:'mac-a-docs',actions:['docs-list_files']},{ref:'mac-a-search'}]);
  assert.deepEqual(agent.grants.toolsets,['other']);
  assert.deepEqual(agent.tools.map(t=>t.toolset),['other']);

  // A disappearing Host retains its original reference. Its replacement
  // doesn't inherit the old grant, even if app and action names match.
  const original = instances.shift();
  instances.push(app('mac-c','docs'));
  await button('外部能力').click();
  assert.ok(await box('mac-a-docs').evaluate(b => b.indeterminate));
  assert.ok(!await box('mac-c-docs').isChecked());
  await box('mac-a-docs').click();
  assert.equal(await permission('mac-a-docs').count(),0);
  await button('保存',dialog).click();
  await dialog.waitFor({state:'hidden'});
  assert.deepEqual(agent.default_selection,[...projectsSelected,{ref:'mac-a-search'}]);
  instances.unshift(original);
  await button('外部能力').click();
  await box('mac-a-docs').click();
  await box('mac-a-docs','default').click();
  await button('保存',dialog).click();
  await dialog.waitFor({state:'hidden'});
  assert.deepEqual(agent.grants,{toolsets:['other']});
  assert.deepEqual(agent.default_selection,[...projectsSelected,{ref:'mac-a-search'},{ref:'mac-a-docs'}]);

  await button('与 Agent 对话').click();
  const picker = p.locator('.composer-area #workspace-select');
  assert.equal(await p.locator('#sidebar #workspace-picker').count(),0);
  await picker.filter({hasText:'新会话已选'}).waitFor();
  await picker.filter({hasText:'mac / Loom One'}).waitFor();
  assert.match(await picker.getAttribute('aria-label'), /mac-a\/docs/);
  const chosen = key => choices.locator('.cap-row[data-ref="' + key + '"] > .cap-line input');
  await capture('draft-picker');
  const choices = p.locator('#new-session-dialog');
  const createWithDefaults = async () => {
    const created = p.waitForResponse(r => r.url().endsWith('/api/sessions') && r.request().method() === 'POST');
    await p.locator('.agent-new-session').click();
    await choices.getByRole('heading',{name:'新建会话'}).waitFor();
    assert.equal(await choices.locator('.cap-row > .cap-line input:checked').count(),4);
    await button('创建', choices).click();
    const response = await created;
    assert.ok(response.ok());
    const body = response.request().postDataJSON();
    assert.equal(body.agent_id,agent.id);
    assert.ok(!('selection' in body));
    assert.ok(await choices.isHidden());
    await p.waitForURL(url => url.hash.includes(session.id));
    await p.locator('#prompt:enabled').waitFor();
    assert.deepEqual(session.selection,agent.default_selection);
  };
  await createWithDefaults();
  await picker.click();
  await choices.getByRole('heading',{name:'本会话的外部能力'}).waitFor();
  await p.locator('#new-session-create:enabled').waitFor();
  assert.equal(await choices.locator('.cap-row > .cap-line input:checked').count(),4);
  assert.ok(!await chosen('mac-b-apps').isChecked());
  await button('清空', choices).click();
  assert.equal(await choices.locator('.cap-row > .cap-line input:checked').count(),0);
  await button('恢复默认', choices).click();
  await chosen('mac-b-apps').click();
  await p.setViewportSize({width:390,height:800});
  await capture('session-resources');
  await assertFitsHorizontally(p, '#new-session-dialog', '#new-session-dialog .session-setup');
  await assertCenteredRow(p, '#new-session-dialog .dialog-heading', ['#new-session-title', '#new-session-close']);
  await assertCenteredRow(p, '#new-session-dialog .dialog-actions', ['#new-session-cancel', '#new-session-create']);
  const enabled = p.waitForResponse(r => r.url().endsWith('/sessions/' + session.id) && r.request().method() === 'PATCH');
  await button('保存',choices).click();
  const saved = await enabled;
  assert.ok(saved.ok());
  assert.deepEqual(saved.request().postDataJSON(),{expected_revision:1,selection:[...agent.default_selection,{ref:'mac-b-apps'}]});
  assert.deepEqual(session.selection,[...agent.default_selection,{ref:'mac-b-apps'}]);
  await picker.filter({hasText:'本会话已选'}).waitFor();
  assert.equal(await picker.locator('#workspace-names').innerText(),'mac / Loom One');
  assert.equal(await picker.locator('#workspace-extra').innerText(),'+4');
  assert.match(await picker.getAttribute('aria-label'),/mac\/one.*mac\/oi/);
  for (const width of [320,390,1280]) {
    await p.setViewportSize({width,height:800});
    const input = await p.locator('#composer').boundingBox(), box = await picker.boundingBox();
    assert.ok(box.y >= input.y + input.height && box.x >= 0 && box.x + box.width <= width);
    await assertFitsHorizontally(p, '#composer', '#workspace-select');
    await assertCenteredRow(p, '.composer-actions', ['#attach-image', '#goal-toggle', '#send']);
    await assertCenteredRow(p, '#workspace-select', [
      '#workspace-scope', '#workspace-projects svg', '#workspace-names', '#workspace-action',
    ]);
    if (width === 1280) {
      assert.equal(await picker.locator('#workspace-names').innerText(),'mac / Loom One、mac / Loom OI');
      assert.equal(await picker.locator('#workspace-extra').innerText(),'+3');
    }
    await capture('chat-picker-' + width);
  }
  await p.setViewportSize({width:390,height:800});
  // A temporarily offline, already selected workspace doesn't prevent the
  // user from revoking management independently of the workspace selection.
  projects[1].status = 'stopped';
  await picker.click();
  await choices.getByRole('heading',{name:'本会话的外部能力'}).waitFor();
  await choices.locator('.cap-stale > .cap-line input:checked').waitFor();
  await chosen('mac-b-apps').click();
  const changed = p.waitForResponse(r => r.url().endsWith('/sessions/' + session.id) && r.request().method() === 'PATCH');
  await button('保存',choices).click();
  await changed;
  assert.deepEqual(requests.filter(r => r.action === 'patch_session').at(-1).body,{expected_revision:1,selection:agent.default_selection});
  assert.deepEqual(session.selection,agent.default_selection);
  await picker.filter({hasText:'1 项不可用'}).waitFor();
  projects[1].status = 'ready';
  await picker.click();
  await chosen('alpha').uncheck();
  await chosen('beta').uncheck();
  const preview = p.waitForResponse(r => r.url().endsWith('/tools/preview') && r.request().postDataJSON().session_id === session.id);
  await button('保存',choices).click();
  await preview;
  assert.deepEqual(session.selection,[{ref:'mac-a-search'},{ref:'mac-a-docs'}]);
  assert.deepEqual(lastPreview,{session_id:session.id});
  await picker.filter({hasText:'mac-a / search'}).waitFor();
  await picker.click();
  await button('清空',choices).click();
  await button('保存',choices).click();
  await picker.filter({hasText:'本会话未选外部能力'}).waitFor();
  assert.deepEqual(session.selection,[]);
  assert.deepEqual(agent.default_selection,[...projectsSelected,{ref:'mac-a-search'},{ref:'mac-a-docs'}]);
  await picker.click();
  await button('恢复默认',choices).click();
  await button('取消',choices).click();
  assert.deepEqual(session.selection,[]);
  await capture('empty-picker');

  // A new conversation starts with the Agent presets. Switching back to
  // the cleared conversation must restore its own selection.
  const cleared = session.id;
  await p.setViewportSize({width:1280,height:800});
  await createWithDefaults();
  await picker.filter({hasText:'mac / Loom One'}).waitFor();
  assert.notEqual(session.id,cleared);
  assert.deepEqual(session.selection,agent.default_selection);
  await p.locator('#session-list .session-button').last().click();
  await p.waitForURL(url => url.hash.includes(cleared));
  await picker.filter({hasText:'本会话未选外部能力'}).waitFor();

  // Change the Agent's scope in place, without switching the active Session.
  await p.setViewportSize({width:1280,height:940});
  const draft = '本会话的草稿';
  await p.locator('#prompt').fill(draft);
  const patchCount = () => requests.filter(r => r.action === 'patch_session').length;
  const sessionWrites = patchCount();
  await button('Agent 设置 · 工作助手').click();
  const tab = name => dialog.getByRole('tab',{name,exact:true});
  await tab('工具管理').click();
  await dialog.getByLabel('工具集 · loom.daily').check();
  await tab('外部能力').click();
  await box('beta').uncheck();
  await box('mac-a-search').uncheck();
  assert.ok(await box('mac-a-search','default').isDisabled());
  await dialog.locator('.cap-guide').first().scrollIntoViewIfNeeded();
  await capture('agent-scope');
  await button('保存', dialog).click();
  await dialog.waitFor({state:'hidden'});
  assert.deepEqual(agent.default_selection,[{ref:'alpha'},{ref:'mac-a-docs'}]);
  assert.deepEqual(agent.allowed_selection,[{ref:'alpha'},{ref:'mac-b-apps'},{ref:'mac-a-docs'}]);
  assert.deepEqual(agent.grants.toolsets,['other']);
  assert.deepEqual(agent.tools.map(t=>t.toolset),['other','loom.daily']);
  assert.ok(p.url().includes(cleared));
  assert.equal(await p.locator('#prompt').inputValue(),draft);
  await picker.filter({hasText:'本会话未选外部能力'}).waitFor();
  // A stale default must interrupt creation, with the missing project still
  // checked. Correct the Agent defaults without losing the original draft.
  const creationCount = () => requests.filter(r => r.action === 'create_session').length;
  const beforeStale = creationCount();
  projects[0].status = 'stopped';
  await p.locator('.agent-new-session').click();
  await choices.locator('.cap-stale > .cap-line input:checked').waitFor();
  assert.ok(await p.locator('#new-session-create').isDisabled());
  assert.equal(creationCount(),beforeStale);
  assert.equal(await choices.getByLabel(/Loom OI|search/).count(),0);
  assert.equal(await choices.locator('.cap-row > .cap-line input:checked').count(),2);
  await capture('agent-defaults');
  projects[0].status = 'ready';
  await p.locator('#session-agent-access').click();
  await box('beta').check();
  await box('alpha','default').uncheck();
  await box('mac-a-search').check();
  await box('mac-a-search','default').check();
  await button('保存',dialog).click();
  await dialog.waitFor({state:'hidden'});
  assert.equal(await choices.locator('.cap-row > .cap-line input:checked').count(),2);
  assert.ok(!await chosen('alpha').isChecked());
  assert.ok(!await chosen('beta').isChecked());
  assert.ok(await chosen('mac-a-search').isChecked());
  assert.ok(await chosen('mac-a-docs').isChecked());
  await chosen('beta').check();
  await p.locator('#session-agent-access').click();
  await box('mac-a-docs','default').uncheck();
  await button('保存',dialog).click();
  await dialog.waitFor({state:'hidden'});
  assert.ok(await chosen('beta').isChecked());
  assert.ok(await chosen('mac-a-docs').isChecked());
  await button('恢复默认',choices).click();
  assert.deepEqual(agent.default_selection,[{ref:'mac-a-search'}]);
  assert.equal(await choices.locator('.cap-row > .cap-line input:checked').count(),1);
  await button('取消',choices).click();
  assert.equal(creationCount(),beforeStale);
  await p.setViewportSize({width:390,height:800});
  await picker.click();
  await p.locator('#session-agent-access').click();
  await permission('beta').waitFor();
  assert.ok(await dialog.evaluate(d => d.scrollWidth <= d.clientWidth));
  await capture('agent-scope-mobile');
  await p.keyboard.press('Escape');
  await dialog.waitFor({state:'hidden'});
  assert.ok(await choices.isVisible());
  assert.equal(await choices.locator('.cap-row > .cap-line input:checked').count(),0);
  await button('取消',choices).click();
  assert.equal(patchCount(),sessionWrites);
  assert.equal(await p.locator('#prompt').inputValue(), draft);
  await p.setViewportSize({width:1280,height:800});

  await p.goto(base + '/webui/#view=workspaces');
  await button('删除', card).click();
  await dialog.getByText(/文件会保留/).waitFor();
  await button('删除工作区',dialog).click();
  await card.waitFor({state:'detached'});
  assert.deepEqual(projects,[initial]);
  await testDeviceInvitation(p, capture);
  assert.deepEqual(errors,[]);
}

async function testDeviceInvitation(p, capture) {
  const original = structuredClone(session), previous = structuredClone(agent);
  const target = {id:'assistant', owner:'qa', name:'随行助手', default_selection:[]};
  const host = 'host-0123456789abcdef0123456789ab6965';
  const remote = {...ref('project-win'), host, name:'云端开发', alias:'deskone', kind:'workspace', ref:'project-win', target:'win/deskone', actions:[{id:'read',name:'read_file'}], ready:true, whole:true};
  const command = 'Write-Output "test only"';
  const path = '**/api/agents/assistant/device-invitations';
  let mode = 'offline', ready = false, polls = 0;
  await p.route('**/api/agents', r => r.fulfill({json:[agent, target]}));
  await p.route('**/api/agents/assistant', r => r.fulfill({json:target}));
  await p.route('**/api/agents/assistant/capabilities', r => r.fulfill({json:ready ? [remote] : []}));
  await p.route('**/api/workspace-managers', r => {
    const managers = [{...manager, projects:catalog()}];
    if (ready) managers.push({instance:'office',host,ready:false,instance_ref:null,actions:[],projects:[remote]});
    return r.fulfill({json:managers});
  });
  await p.route(path, r => {
    assert.equal(r.request().method(),'POST');
    assert.deepEqual(r.request().postDataJSON(),{});
    if (mode === 'offline') return r.fulfill({status:503, json:{error:'未配置设备接入服务'}});
    const expires_at = new Date(Date.now() + (mode === 'expired' ? -1000 : 60000)).toISOString();
    return r.fulfill({json:{command,host_id:host,instance_id:'office',expires_at}});
  });
  await p.route(path + '/' + host, r => {
    assert.equal(r.request().method(),'GET');
    if (++polls === 1) return r.fulfill({status:503, json:{}});
    return r.fulfill({json:ready ? {state:'ready',workspace:remote} : {state:'waiting'}});
  });
  await p.reload();
  await p.evaluate(() => Object.defineProperty(navigator, 'clipboard', {value:{
    writeText(value) { window.copied = value; },
  }}));
  await p.goto(base + '/webui/#agent=desktop&session=' + original.id);
  await p.locator('#prompt:enabled').waitFor();
  await p.goto(base + '/webui/#view=workspaces');
  const add = p.locator('#device-add'), targetSelect = p.locator('#device-agent');
  await targetSelect.selectOption(target.id);
  await add.click();
  await p.locator('#device-status[data-state=error]').filter({hasText:'未配置设备接入服务'}).waitFor();
  mode = 'expired';
  await add.click();
  await p.locator('#device-status[data-state=expired]').waitFor();
  assert.equal(await p.locator('#device-command').count(), 0);
  mode = 'active';
  await add.click();
  await p.locator('#device-status[data-state=retrying]').waitFor();
  await p.locator('#device-status[data-state=waiting]').waitFor();
  assert.ok(await targetSelect.isDisabled());
  await p.locator('.device-join').getByRole('button',{name:'关闭'}).click();
  assert.equal(await p.locator('#device-command').count(), 0);
  assert.ok(await targetSelect.isEnabled());
  await add.click();
  await p.locator('#device-status[data-state=waiting]').waitFor();
  assert.equal(await p.locator('#device-command').getAttribute('type'), 'password');
  await p.locator('#device-copy').click();
  await p.locator('#device-copy').filter({hasText:'已复制'}).waitFor();
  assert.equal(await p.evaluate(() => window.copied), command);
  assert.ok(!await p.evaluate(value =>
    [location.href,document.body.innerText,JSON.stringify(localStorage),JSON.stringify(sessionStorage)]
      .some(text => text.includes(value)), command));
  await capture('device-waiting');
  await p.setViewportSize({width:320,height:800});
  await assertFitsHorizontally(p, '#desk-panel', '#desk-content', '.device-join', '.device-command');
  await capture('device-waiting-mobile');
  await p.setViewportSize({width:1280,height:800});
  ready = true;
  const status = p.locator('#device-status[data-state=ready]');
  await status.filter({hasText:'云端开发（设备 · 6965）'}).waitFor();
  assert.ok((await status.getAttribute('title')).includes(host));
  const device = p.locator('.ws-host').filter({hasText:'设备 · 6965'});
  await device.locator('.oi-state.ready').filter({hasText:'已就绪'}).waitFor();
  assert.doesNotMatch(await device.innerText(), /离线|host-[\da-f]{32}/);
  assert.match(await device.innerText(), /仅执行/);
  assert.equal(await device.getByRole('button',{name:'新建工作区'}).count(),0);
  assert.equal(await p.locator('#device-command').count(), 0);
  assert.deepEqual(session, original);
  assert.deepEqual(agent, previous);
  await capture('device-ready');
  await p.locator('#device-new-session').click();
  const dialog = p.locator('#new-session-dialog'), project = dialog.locator('.cap-row > .cap-line input');
  await project.waitFor();
  const option = dialog.locator('.cap-row').filter({hasText:'设备 · 6965'});
  assert.equal(await option.locator('strong').innerText(),'设备 · 6965 / 云端开发');
  assert.equal(await option.getAttribute('data-host'),host);
  assert.ok(!(await dialog.innerText()).includes(host));
  await capture('device-session');
  assert.ok(!await project.isChecked());
  await p.locator('#new-session-cancel').click();
  await p.locator('#desk-chat').click();
  await p.waitForURL(url => url.hash.includes(original.id));
  await p.locator('.agent-new-session[data-agent-id=assistant]').click();
  await project.waitFor();
  assert.ok(!await project.isChecked());
  await project.check();
  const created = p.waitForResponse(r => r.url().endsWith('/api/sessions') && r.request().method() === 'POST');
  await p.locator('#new-session-create').click();
  const body = (await created).request().postDataJSON();
  assert.equal(body.agent_id,target.id);
  assert.deepEqual(body.selection,[{ref:'project-win'}]);
  await p.waitForURL(url => url.hash.includes(body.id));
  console.log('PASS device invitation errors, expiry, command, automatic discovery and explicit workspace choice');
}
(async () => {
  const browser = await chromium.launch({executablePath:process.env.LOOM_BROWSER_EXECUTABLE || undefined});
  try {
    const page = await browser.newPage({viewport:{width:1280,height:880}});
    page.setDefaultTimeout(5000);
    page.on('pageerror',e => errors.push(e.message));
    await test(page);
    console.log('PASS workspace lifecycle, idempotent retry, Agent policy, Host restrictions, multi-select defaults and explicit Session changes');
  } finally { await browser.close(); }
})().catch(e=>{console.error(e,errors);process.exitCode=1;});
