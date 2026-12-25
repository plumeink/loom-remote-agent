'use strict';
// Exercise ONLY a fresh local stack with an explicitly configured model.
// The test must not accept a conversation captured during a previous run.
const {chromium} = require(process.env.LOOM_PLAYWRIGHT_MODULE || 'playwright');
const assert = require('node:assert/strict');
const url = process.env.CHAT_LAB_URL;
const token = process.env.CHAT_LAB_TOKEN;
assert(token && /^http:\/\/127\.0\.0\.1:\d+$/.test(url));
const title = 'Loom 开发组';
const agents = ['小明','小红'];

async function run() {
  const browser = await chromium.launch({headless:true, executablePath:process.env.LOOM_BROWSER_EXECUTABLE || undefined});
  const page = await browser.newPage({viewport:{width:1380,height:960}});
  page.setDefaultTimeout(12000);
  const errors = [];
  page.on('pageerror', e => errors.push(e.message));
  const click = id => page.locator('#'+id).click();
  const read = async data => {
    const res = await page.request.fetch(url + '/api/chat', {
      headers:{Authorization:'Bearer ' + token}, method:data?'POST':'GET', data,
    });
    assert.equal(res.status(),200);
    return res.json();
  };
  try {
    const state = await read();
    assert.equal(state.enabled,true);
    const handoff=process.argv.includes('--handoff');
    if (handoff) {
      assert.equal(state.agents.length,2);
      assert.equal(state.scopes.length,1);
      assert.equal(state.scopes[0].title,title);
    } else assert(!state.agents.length && !state.scopes.length, 'use a fresh dedicated Chat lab');
    await page.goto(url + '/webui/');
    await click('connection-button');
    await page.locator('#token-input').fill(token);
    await click('credential-save');
    await page.locator('#desk-nav[data-connected=true]').waitFor({state:'attached'});
    if (handoff) {
      await page.locator('[data-kind=群聊] .lc-open').click();
      await page.locator('.lc-line-msg').nth(6).waitFor();
      const msg=page.locator('#chat-message');
      await msg.fill('稍后补充发布说明。');
      await page.locator('.lc-to-dm[title="私聊 小明"]').first().click();
      await page.locator('.lc-welcome').waitFor();
      await page.getByRole('button',{name:'请 TA 联系其他 Agent'}).click();
      await page.locator('.lc-dialog .lc-item').filter({hasText:'小红'}).click();
      assert.equal(await msg.inputValue(),'请你私聊「小红」，');
      await msg.press('End');
      await msg.pressSequentially('确认回归测试结果。');
      await msg.press('Enter');
      await page.locator('.lc-bubble').filter({hasText:'确认回归测试结果'}).waitFor();
      await page.locator('[data-kind=群聊] .lc-open').click();
      await page.locator('.lc-line-msg').nth(6).waitFor();
      assert.equal(await msg.inputValue(),'稍后补充发布说明。');
      await msg.clear();
      const recents=page.locator('#chat-recents');
      assert.equal(await recents.locator('.lc-recent').count(),3);
      assert.equal(await recents.locator('[data-kind=群聊]').count(),1);
      assert.equal(await recents.locator('[data-kind=私聊]').count(),2);
      assert.equal(await recents.locator('.lc-new-work,.lc-work-mark').count(),0);
      assert.deepEqual(errors,[]);
      if (process.env.CHAT_LAB_SCREENSHOT) {
        await page.evaluate(()=>Promise.all(document.getAnimations().filter(a=>a.effect.getTiming().iterations!==Infinity).map(a=>a.finished.catch(()=>{}))));
        await page.screenshot({path:process.env.CHAT_LAB_SCREENSHOT});
      }
      console.log('PASS WebUI opened DM from avatar, sent delegation and resumed original group.');
      return;
    }
    for (const name of agents) {
      await click('new-agent');
      await page.locator('#new-agent-name').fill(name);
      await click('new-agent-submit');
      await page.locator('#new-agent-dialog').waitFor({state:'hidden'});
    }
    await click('chat-new-group');
    await page.locator('#chat-group-title').fill(title);
    for (const name of agents) await page.getByRole('checkbox',{name,exact:true}).check();
    await page.getByRole('button',{name:'创建群聊',exact:true}).click();
    await page.locator('.lc-welcome').waitFor();
    const ready = await read();
    assert.equal(ready.scopes.length,1);
    const room = ready.scopes[0];
    assert.equal(room.title,title);
    assert.equal(room.members.length,3);
    const [a,b] = agents.map(name => ready.agents.find(x=>x.name===name).actor);
    assert.notDeepEqual(a,b);
    const task = '@小明 请和小红讨论服务重启后怎样验证消息不重复。你先用一句话给出思路并提及小红，请她用一句话补充反例。两人各发一次就结束。';
    await page.locator('#chat-message').fill(task);
    await page.locator('#chat-message').press('Enter');
    await page.waitForFunction(names => names.every(n=>
      [...document.querySelectorAll('article.lc-line-msg:not(.lc-self) .lc-byline strong')]
        .some(e=>e.textContent===n)),agents,{timeout:105000});
    const {messages} = await read({action:'read_history',arguments:{scope_id:room.scope_id}});
    assert.deepEqual(messages.slice(0,3).map(m=>m.author),[ready.me,a,b]);
    assert.deepEqual(messages[0].mentions,[a]);
    assert.deepEqual(messages[1].mentions,[b]);
    assert.deepEqual(errors,[]);
    console.log('PASS WebUI created two Agents, group, user → 小明 → 小红 through Chat.');
    if (process.env.CHAT_LAB_SCREENSHOT) {
      await page.evaluate(()=>Promise.all(document.getAnimations().filter(a=>a.effect.getTiming().iterations!==Infinity)
        .map(a=>a.finished.catch(()=>{}))));
      await page.screenshot({path:process.env.CHAT_LAB_SCREENSHOT});
    }
  } finally {
    await browser.close();
  }
}
run().catch(err=>{console.error(err);process.exitCode=1;});
