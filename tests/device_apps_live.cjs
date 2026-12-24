// Driven by device_apps_windows.py. No network mocks or intercepted commands.
const {chromium} = require(process.env.LOOM_PLAYWRIGHT_MODULE || 'playwright-core');
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');

async function run() {
  const {base,token,host,other,directory,versions,artifacts} = JSON.parse(fs.readFileSync(0,'utf8'));
  assert.match(base,/^http:\/\/127\.0\.0\.1:\d+$/);
  const browser = await chromium.launch({executablePath:process.env.LOOM_BROWSER_EXECUTABLE,headless:true});
  const page = await browser.newPage({viewport:{width:1440,height:960}});
  page.setDefaultTimeout(16000);
  const errors = [];
  page.on('pageerror', e => errors.push(e.message));
  const card = page.locator('article[data-package="code-mode"]');
  const dialog = page.locator('#desk-dialog');
  const button = (scope,name) => scope.getByRole('button',{name,exact:true});
  const shot = async name => {
    if (artifacts) await page.screenshot({animations:'disabled',path:path.join(artifacts,name+'.png')});
  };
  const grants = async agent => {
    const r = await page.request.get(base+'/api/agents/'+agent+'/capabilities',{headers:{Authorization:'Bearer '+token}});
    assert.equal(r.ok(),true);
    return (await r.json()).filter(x=>x.host===host&&x.kind==='app'&&x.name==='code-mode');
  };
  let selected = host;
  const submit = async (name,action) => {
    const pending = page.waitForResponse(r=>r.url().endsWith('/'+selected+'/'+action) && r.request().method()==='POST');
    await button(dialog,name).click();
    const response = await pending;
    const data = await response.json();
    assert.equal(response.ok(),true,action+' failed: '+(data.error || response.status()));
    await dialog.waitFor({state:'hidden'});
    return data;
  };
  try {
    await page.goto(base+'/webui/#view=discover');
    await page.locator('#connection-button').click();
    await page.locator('#token-input').fill(token);
    await page.locator('#credential-save').click();
    await page.locator('#credential-dialog').waitFor({state:'hidden'});
    await page.locator('#desk-nav [data-section=discover]').click();
    const panel = page.locator('.da-panel');
    await panel.getByLabel('Agent',{exact:true}).selectOption('assistant');
    await panel.getByLabel('目标设备',{exact:true}).selectOption(host);
    await card.waitFor();
    assert.equal(await panel.getByLabel('目标设备',{exact:true}).inputValue(),host);
    await page.locator('article[data-package="bundle:workspace"]').waitFor();
    await shot('registry');
    await card.locator('select').selectOption(versions[0]);
    await button(card,'安装').click();
    await dialog.getByLabel('安装后启动实例').check();
    await dialog.getByText('创建实例 · code-mode').waitFor();
    await dialog.getByLabel('同时授权当前 Agent 使用下列操作').check();
    await dialog.getByText('创建实例 · code-mode').waitFor();
    await shot('install');
    const installed = await submit('确认安装','install_app');
    assert.equal(installed.version,versions[0]);
    assert.equal(installed.refresh,'ready');
    const published=await grants('assistant');
    assert.equal(published.length,1);
    assert.ok(published[0].actions.length);
    for (const explicit of [false,true]) {
      const response=await page.request.post(base+'/api/sessions',{
        headers:{Authorization:'Bearer '+token},
        data:{agent_id:'assistant',selection:explicit ? [{ref:published[0].ref}] : []}
      });
      assert.equal(response.ok(),true);
      const session=await response.json();
      assert.equal(session.selection.some(row=>row.ref===published[0].ref),explicit);
    }
    assert.equal((await grants('other')).length,0);
    await page.locator('#desk-nav [data-section=devices]').click();
    await button(card,'升级').click();
    await dialog.getByText(/升级会暂停/).waitFor();
    await shot('upgrade');
    const upgraded = await submit('确认升级','upgrade_app');
    assert.equal(upgraded.version,versions.at(-1));
    assert.ok(upgraded.restarted.includes('code-mode'));
    assert.equal(upgraded.refresh,'ready');
    assert.equal((await grants('assistant'))[0].ref,published[0].ref);
    await button(card,'卸载').click();
    assert.ok(await button(dialog,'确认卸载').isDisabled());
    await button(dialog,'取消').click();
    for (const [action,op] of [['停止','stop'],['启动','start'],['停止','stop'],['移除','remove']]) {
      await card.locator('summary').click();
      if (op==='stop') await shot('devices');
      await button(card,action).click();
      await submit('确认'+action+'实例',op+'_instance');
      assert.equal((await grants('assistant')).length,op==='start'?1:0);
    }
    await button(card,'卸载').click();
    await submit('确认卸载','uninstall_app');
    await card.waitFor({state:'detached'});
    assert.equal((await grants('assistant')).length,0);
    selected=other;
    await page.locator('#desk-nav [data-section=discover]').click();
    await panel.getByLabel('目标设备',{exact:true}).selectOption(other);
    const bundle = page.locator('article[data-package="bundle:workspace"]');
    await button(bundle,'安装').click();
    await dialog.locator('input[name=root]').fill(directory);
    await dialog.locator('input[name=name]').fill('Read only');
    await button(dialog,'预览安装').click();
    await submit('确认安装','install_app');
    await page.locator('#desk-nav [data-section=devices]').click();
    await button(bundle,'卸载').click();
    assert.ok(await button(dialog,'确认卸载').isDisabled());
    await button(dialog,'取消').click();
    const manager=page.locator('article[data-package="workspace"]');
    for(const [verb,op] of [['停止','stop'],['移除','remove']]){
      await manager.locator('summary').click();
      await button(manager,verb).click();
      if (op==='remove') {
        assert.match(await dialog.innerText(), /一并移除的子实例/);
        for (const revision of [undefined, '0'.repeat(64)]) {
          const rejected = await page.request.post(base+'/api/agents/assistant/device-apps/'+other+'/remove_instance',{
            headers:{Authorization:'Bearer '+token},data:{instance_id:'workspace-manager',cleanup_revision:revision}
          });
          assert.equal(rejected.status(),422);
        }
        await shot('release');
      }
      const result=await submit('确认'+verb+'实例',op+'_instance');
      if (op==='remove') assert.ok(result.released_instances?.length > 0);
    }
    await button(bundle,'卸载').click();
    const removed=await submit('确认卸载','uninstall_app');
    assert.ok(removed.retained_packages.includes('filesystem'));
    console.log('PASS second device, read-only workspace Bundle, uninstall retained packages');
    assert.deepEqual(errors,[]);
    console.log('PASS Chromium, real install & run, upgrade with restart, referenced uninstall blocked, stop/start/remove/uninstall');
  } catch (e) {
    if (await page.locator('#credential-dialog').isHidden()) await shot('failure');
    throw e;
  } finally {
    await browser.close();
  }
}
run().catch(e=>{console.error(e);process.exitCode=1;});
