'use strict';
// Browser-facing controls only. Live delivery, models and restarts use chat_stack.py.
const assert = require('node:assert/strict');
const path = require('node:path');
const {chromium} = require(process.env.LOOM_PLAYWRIGHT_MODULE || 'playwright');
const {assertFitsHorizontally} = require('./browser_layout.cjs');

const base = 'http://127.0.0.1:7360/webui/';
const ui = path.join(__dirname, '../src/catalog/bundled/webui');
const actor = subject => ({issuer:'qa.chat',subject});
const agents = [{id:'agent-a',name:'小明'},{id:'agent-b',name:'小红'}].map(a => ({...a,owner:'qa'}));
const me = actor('me');
const member = actor => ({actor,permissions:['read','send'],revision:1});
const everyone = ['read','send','invite','remove','manage'];
const events = [], errors = [], scopes = [], history = [];
const workSessions = [
  {owner:'qa',agent_id:'agent-a',id:'qa-work',title:'检查发布日志',created_at:1730358000},
  {owner:'qa',agent_id:'agent-a',id:'qa-hidden',title:'内部私聊推理',chat_route:true},
  {owner:'other',agent_id:'agent-b',id:'someone',title:'另一个账号'}
];
let enabled = false, offline = false;
async function serve(route) {
  const req = route.request();
  const url = new URL(req.url());
  if (url.origin !== new URL(base).origin) return route.abort();
  if (url.pathname.startsWith('/webui/')) {
    const file = url.pathname.slice('/webui/'.length) || 'index.html';
    if (!/^(?:fonts\/)?[\w-][\w.-]*$/.test(file)) return route.abort();
    return route.fulfill({path:path.join(ui,file)});
  }
  const send = json => route.fulfill({json});
  const dest = url.pathname.slice('/api/'.length);
  if (dest === 'webui/session') return send({session:'webui-test'});
  if (dest === 'identity') return send({owner:'qa',admin:true,chat_enabled:enabled});
  if (dest === 'agents') return send(agents);
  if (dest === 'openapi.json') return send({paths:{}});
  if (dest==='sessions' && offline) return send([]);
  if (dest==='agents/agent-a') return send(agents[0]);
  if (dest==='sessions' && req.method()==='POST') {
    const session={...req.postDataJSON(),owner:'qa',title:'新的工作记录'};
    workSessions.push(session);
    return send(session);
  }
  if (dest==='sessions') {
    events.push({action:'listSessions',agent:url.searchParams.get('agent_id')});
    return send(workSessions);
  }
  if (dest==='sessions/qa-work/context/items')
    return send([{role:'user',content:'上次查到了第 7 行。'}]);
  if (dest !== 'chat') return send([]);
  if (offline) return route.fulfill({status:502,json:{error:'Chat offline'}});
  events.push(req.method()==='POST' ? req.postDataJSON() : {action:'index'});
  if (req.method()==='GET') return send({enabled,me,scopes:scopes.map(s=>{
    const m = history.findLast(m=>m.scope_id===s.scope_id);
    return {...s,last_position:m?.position||0,last_message:m && {...m,preview:m.content}};
  }),agents:agents.map(a=>({
    agent_id:a.id,name:a.name,actor:actor(a.id),policy:'default',scopes:{},self_manage:false,
    expected_replies:a.id==='agent-b',
  }))});
  const {action, arguments:args} = events.at(-1);
  const room = scopes.find(s=>s.scope_id===args.scope_id);
  switch (action) {
    case 'create_group':
      scopes.push({scope_id:'group1',kind:'group',title:args.title,permissions:everyone,
        members:[member(me),...args.members.map(member)]});
      return send(scopes[0]);
    case 'open_dm':
      scopes.push({scope_id:'dm1',kind:'dm',title:'',permissions:['read','send'],members:[member(me),member(args.peer)]});
      return send({scope_id:'dm1'});
    case 'get_scope': return send(room);
    case 'read_history':
      return send({messages:history.filter(m=>m.scope_id===args.scope_id && m.position>args.after)
        .slice(0,args.limit),has_more:false});
    case 'send_message': {
      const msg = {message_id:'m'+(history.length+1),position:history.length+1,scope_id:args.scope_id,
        created_at:new Date().toISOString(),author:me,mentions:args.mentions,content:args.content,reply_to_message_id:args.reply_to};
      history.push(msg);
      return send(msg);
    }
    case 'set_policy': return send({ok:true});
    case 'remove_member': room.members=room.members.filter(m=>m.actor.subject!==args.actor.subject);return send({});
    case 'invite_member': room.members.push(member(args.actor)); return send({});
    case 'leave_group': scopes.splice(scopes.indexOf(room),1);return send({});
    case 'set_member_permissions':
      room.members.find(m=>m.actor.subject===args.actor.subject).permissions=args.permissions; return send({});
  }
  return route.fulfill({status:400,json:{error:'Unexpected request'}});
}
async function test(page) {
  page.on('pageerror',e => errors.push(e.message));
  page.on('dialog',d=>d.accept());
  await page.route('**/*',serve);
  const button = name => page.getByRole('button',{name,exact:true});
  const snap = async name => {
    if (process.env.LOOM_WORKBENCH_SCREENSHOTS)
      await page.screenshot({animations:'disabled',path:path.join(process.env.LOOM_WORKBENCH_SCREENSHOTS,name+'.png')});
  };
  await page.goto(base+'#view=inbox');
  await page.locator('#desk-nav[data-connected=true]').waitFor({state:'attached'});
  assert.equal(await page.locator('#chat-nav').isVisible(),false);
  assert.equal(events.length,0);
  enabled=true;
  offline=true;
  await page.goto('about:blank');
  await page.goto(base);
  await page.locator('#chat-work[aria-pressed=true]').waitFor();
  await page.locator('.agent-directory').waitFor();
  offline=false;
  await page.goto('about:blank');
  await page.goto(base+'#view=inbox');
  await page.locator('#chat-inbox').click();
  await page.locator('.lc-directory').waitFor();
  const recents=page.locator('#chat-recents');
  const chatOnly=async()=>{
    assert.equal(await recents.locator('.lc-recent:not([data-kind="私聊"],[data-kind="群聊"])').count(),0);
    assert.equal(await recents.locator('.lc-new-work,.lc-work-mark').count(),0);
    assert.doesNotMatch(await recents.innerText(),/检查发布日志|新的工作记录|内部私聊推理|另一个账号/);
  };
  await recents.getByText('小明',{exact:true}).waitFor();
  await chatOnly();
  assert.equal(await recents.locator('.lc-recent').count(),2);
  assert.ok(!events.some(e=>e.action==='listSessions'),'Chat should not fetch work sessions');
  await page.locator('#chat-work').click();
  await page.locator('.agent-directory').waitFor();
  await page.locator('#chat-inbox').click();
  await snap('chat-home');
  await button('唤醒策略').click();
  const exact = page.getByRole('checkbox',{name:'小明 的精确短答唤醒'});
  assert.equal(await exact.isChecked(),false);
  assert.equal(await page.getByRole('checkbox',{name:'小红 的精确短答唤醒'}).isChecked(),true);
  await page.locator('dialog.lc-dialog input[type=checkbox]').first().check();
  await page.locator('.lc-dialog').getByText('已保存').waitFor();
  const lastPolicy = () => events.filter(e=>e.action==='set_policy').at(-1).arguments;
  assert.deepEqual(lastPolicy(),{agent_id:'agent-a',policy:'default',self_manage:true,expected_replies:false});
  await exact.check();
  await page.locator('.lc-dialog').getByText('已保存').waitFor();
  assert.deepEqual(lastPolicy(),{agent_id:'agent-a',policy:'default',self_manage:true,expected_replies:true});
  await exact.uncheck();
  await page.locator('.lc-dialog').getByText('已保存').waitFor();
  assert.deepEqual(lastPolicy(),{agent_id:'agent-a',policy:'default',self_manage:true,expected_replies:false});
  await page.keyboard.press('Escape');
  await page.locator('#chat-new-group').click();
  await page.locator('#chat-group-title').fill('Loom 开发组');
  for(const a of agents) await page.getByRole('checkbox',{name:a.name,exact:true}).check();
  await page.getByLabel('搜索群成员').fill('小明');
  assert.equal(await page.locator('.lc-pick:visible').count(),1);
  await page.getByLabel('搜索群成员').clear();
  await snap('chat-new');
  await button('创建群聊').click();
  await page.locator('.lc-welcome').waitFor();
  assert.deepEqual(events.find(e=>e.action==='create_group').arguments.members,[actor('agent-a'),actor('agent-b')]);
  const msg=page.locator('#chat-message');
  await button('@小明').click();
  await msg.fill('请和小红讨论一下今天的发布计划。');
  await msg.press('Enter');
  await page.locator('.lc-bubble').first().waitFor();
  assert.deepEqual(history[0].mentions,[actor('agent-a')]);
  history.push({message_id:'m2',scope_id:'group1',position:2,created_at:new Date().toISOString(),
    author:actor('agent-a'),content:'我来负责把版本打包。',mentions:[actor('agent-b')]});
  await page.locator('article.lc-line-msg:not(.lc-self)').waitFor();
  const group=page.locator('[data-kind=群聊] .lc-open');
  assert.equal(await group.getAttribute('aria-current'),'page');
  await group.getByText('小明：我来负责把版本打包。').waitFor();
  await snap('chat-room');
  await button('回复').last().click();
  await msg.fill('@小红 那测试交给你了。');
  await msg.press('Enter');
  await page.locator('.lc-quote').waitFor();
  assert.deepEqual(history.at(-1).mentions,[actor('agent-b')]);
  assert.equal(history.at(-1).reply_to_message_id,'m2');
  // Switching to a participant opens a private scope, preserving the original chat.
  await msg.fill('等你测试后我再合并。');
  await button('私聊 小明').click();
  await page.locator('.lc-welcome').waitFor();
  assert.equal(await msg.inputValue(),'');
  await group.getByText('草稿').waitFor();
  await button('请 TA 联系其他 Agent').click();
  await page.locator('.lc-dialog .lc-item').filter({hasText:'小红'}).click();
  assert.equal(await msg.inputValue(),'请你私聊「小红」，');
  assert.equal(history.length,3);
  await msg.fill('请你私聊「小红」，商量一下回滚方案。');
  await msg.press('Enter');
  await page.locator('.lc-bubble').waitFor();
  assert.equal(history.at(-1).scope_id,'dm1');
  const receipt=page.locator('.lc-receipt');
  assert.equal(await receipt.innerText().then(s=>s.replace(/\s+/g,'')),'已发送给小明');
  await snap('chat-sent');
  await chatOnly();
  await button('私聊设置').click();
  await page.locator('dialog.lc-dialog').waitFor();
  assert.equal(await button('新建工作会话').count(),0);
  await page.keyboard.press('Escape');
  await button('邀请其他 Agent 建群').click();
  assert.equal(await page.getByRole('checkbox',{name:'小明'}).isChecked(),true);
  await page.keyboard.press('Escape');
  history.push({message_id:'m5',scope_id:'group1',position:4,created_at:new Date().toISOString(),
    author:actor('agent-b'),content:'好的，验证完会回到这里。'});
  await group.locator('.lc-unread').waitFor({timeout:11000});
  await snap('chat-direct');
  await page.keyboard.press('Control+k');
  await page.locator('#quick-query').fill('Loom 开发组');
  await page.locator('#quick-query').press('Enter');
  await page.locator('.lc-bubble').filter({hasText:'验证完'}).waitFor();
  assert.equal(await msg.inputValue(),'等你测试后我再合并。');
  assert.equal(await group.locator('.lc-unread').count(),0);
  await msg.clear();
  await snap('chat-continued');
  const motion=()=>page.locator('.lc-room').evaluate(e=>getComputedStyle(e).animationName);
  assert.match(await motion(),/lc-rise/);
  await page.emulateMedia({reducedMotion:'reduce'});
  assert.equal(await motion(),'none');
  // A member joined elsewhere while this tab was open. Both the roster and the
  // audience must catch up without dropping the in-memory draft.
  await msg.fill('同步成员，暂不发送');
  scopes[0].members.push(member(actor('observer')));
  await page.evaluate(()=>document.dispatchEvent(new Event('visibilitychange')));
  await page.locator('.lc-title').getByText('4 人').waitFor();
  assert.equal(await msg.inputValue(),'同步成员，暂不发送');
  scopes[0].members.pop();
  await page.evaluate(()=>document.dispatchEvent(new Event('visibilitychange')));
  await page.locator('.lc-title').getByText('3 人').waitFor();
  await page.locator('#connection-button').click();
  await page.locator('#token-input').fill('browser-test-only');
  await page.locator('#credential-save').click();
  await page.locator('#credential-save').waitFor({state:'hidden'});
  await page.locator('.lc-bubble').filter({hasText:'验证完'}).waitFor();
  assert.equal(await msg.inputValue(),'同步成员，暂不发送');
  await msg.clear();
  await page.setViewportSize({width:375,height:780});
  await assertFitsHorizontally(page,'#desk-panel','.lc-room','.lc-feed','.lc-composer');
  await snap('chat-mobile');
  await page.locator('#sidebar-toggle').click();
  await assertFitsHorizontally(page,'#sidebar','#chat-recents');
  await snap('chat-mobile-list');
  await group.click();
  await page.locator('#sidebar').waitFor({state:'hidden'});
  await button('群成员与设置').click();
  await page.getByLabel('小红 的唤醒策略').selectOption('active');
  assert.equal(await page.getByRole('checkbox',{name:/精确短答唤醒/}).count(),0);
  await page.locator('.lc-dialog').getByText('已保存').waitFor();
  assert.deepEqual(events.filter(e=>e.action==='set_policy').at(-1).arguments,
    {agent_id:'agent-b',scope_id:'group1',policy:'active'});
  await assertFitsHorizontally(page,'.lc-dialog');
  await snap('chat-members');
  await button('禁言').last().click();
  await button('群成员与设置').click();
  await button('取消禁言').waitFor();
  await button('移除').last().click();
  await button('群成员与设置').click();
  await button('邀请').click();
  await button('群成员与设置').click();
  await page.keyboard.press('Escape');
  for(let i=5;i<=90;i++) history.push({message_id:'more'+i,scope_id:'group1',position:i,
    created_at:new Date().toISOString(),author:actor('agent-a'),content:'记录 '+i});
  await page.reload();
  await page.locator('.lc-bubble').filter({hasText:'记录 90'}).waitFor();
  assert.equal(await page.locator('.lc-line-msg').count(),50);
  await button('查看更早的消息').click();
  await page.locator('.lc-line-msg').nth(89).waitFor();
  const feed=page.locator('.lc-feed');
  const position=()=>feed.evaluate(e=>e.scrollTop);
  const prior=await position();
  history.push({message_id:'m91',scope_id:'group1',position:91,created_at:new Date().toISOString(),
    author:actor('agent-b'),content:'读旧消息时收到的新消息'});
  await page.evaluate(()=>document.dispatchEvent(new Event('visibilitychange')));
  await page.locator('.lc-bubble').filter({hasText:'读旧消息时'}).waitFor();
  assert.equal(await position(),prior);
  await page.locator('.lc-latest').click();
  assert.ok(await position()>prior);
  await button('群成员与设置').click();
  await button('退出群聊').click();
  await page.locator('.lc-directory').waitFor();
  await assertFitsHorizontally(page,'.lc-directory');
  await page.locator('.lc-item').first().click();
  await msg.fill('你好');
  await msg.press('Enter');
  await page.locator('.lc-bubble').filter({hasText:'你好'}).waitFor();
  await assertFitsHorizontally(page,'.lc-room','.lc-tools','.lc-composer');
  await snap('chat-mobile-private');
  assert.equal(events.filter(e=>e.action==='open_dm').length,1);
  assert.equal(history.at(-1).scope_id,'dm1');
  assert.equal(history.at(-1).mentions,undefined);

  // Work stays with the Agent, even after creating and resuming sessions.
  await page.setViewportSize({width:1280,height:800});
  await page.locator('#chat-work').click();
  await page.locator('.agent-row[data-agent-id=agent-a]').click();
  const work=page.locator('#session-list');
  const old=work.getByRole('button',{name:'检查发布日志'});
  await old.waitFor();
  assert.equal(await work.locator('.session-button').count(),1);
  assert.equal(events.find(e=>e.action==='listSessions')?.agent,'agent-a');
  await page.locator('.agent-new-session[data-agent-id=agent-a]').click();
  await work.getByRole('button',{name:'新的工作记录'}).waitFor();
  assert.equal(workSessions.at(-1).agent_id,'agent-a');
  await old.click();
  await page.locator('.message-user').filter({hasText:'上次查到了第 7 行。'}).waitFor();
  await page.locator('#prompt:enabled').waitFor();
  assert.equal(new URLSearchParams(new URL(page.url()).hash.slice(1)).get('session'),'qa-work');
  await page.locator('#chat-inbox').click();
  await recents.getByText('小明',{exact:true}).waitFor();
  await chatOnly();
  assert.equal(await recents.locator('.lc-recent').count(),2);
  assert.deepEqual(errors,[]);
}
(async()=>{
  const browser=await chromium.launch({headless:true,executablePath:process.env.LOOM_BROWSER_EXECUTABLE || undefined});
  const page=await browser.newPage({viewport:{width:1280,height:800}});
  page.setDefaultTimeout(6200);
  try { await test(page); console.log('PASS Chat-only recents, Agent work sessions, DM, group, handoff draft, unread, search, history, membership, mobile and disabled state'); }
  catch(err) { console.error(errors,events.slice(-4),await page.locator('body').innerText().then(t=>t.slice(-350))); throw err; }
  finally { await browser.close(); }
})().catch(err=>{console.error(err);process.exitCode=1;});
