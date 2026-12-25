// Real RA + OIS. Run only from device_join_windows.py against its private fixture.
const { chromium } = require(process.env.LOOM_PLAYWRIGHT_MODULE || 'playwright-core');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const {spawn} = require('node:child_process');

async function join(cmd, root, project) {
  const system = process.env.SystemRoot;
  const appdata = path.join(root,'Local');
  const roaming = path.join(root,'Roaming');
  const temp = path.join(root,'Temp');
  for (const directory of [appdata,roaming,temp]) fs.mkdirSync(directory, {recursive:true});
  const system32 = path.join(system,'System32');
  const windowsPS = path.join(system32,'WindowsPowerShell','v1.0');
  const env = {SystemRoot:system, SystemDrive:process.env.SystemDrive, windir:system,
    LOCALAPPDATA:appdata,APPDATA:roaming,USERPROFILE:root,TEMP:temp,TMP:temp,
    USERNAME:process.env.USERNAME,COMSPEC:process.env.COMSPEC,PATHEXT:process.env.PATHEXT,
    Path:[system32,system,windowsPS].join(';'),NO_PROXY:'*'};
  // No compiler, pwsh, source tree, existing OIC profile or installed CLI.
  const proc = spawn(path.join(windowsPS,'powershell.exe'),['-NoProfile','-Command',cmd],
    {env,cwd:root,windowsHide:true,timeout:120000});
  let stderr = '';
  proc.stdout.resume();
  proc.stderr.on('data',chunk=>{stderr+=chunk.toString()});
  proc.stdin.on('error',()=>{});
  proc.stdin.end([project,'deskone','n','n','y','n','y',''].join('\r\n'));
  const code=await new Promise(resolve=>proc.on('close',resolve));
  if(code!==0) {
    // Do not echo a PowerShell line or its short-lived invite.
    const details=stderr.split(/\r?\n/).filter(s=>!/[{}]|poll_token|Bearer|^\+/.test(s)).map(x=>x.slice(0,180));
    throw Error('Windows bootstrap failed '+code+' '+details.slice(-10).join('\n'));
  }
  assert.equal(fs.readdirSync(appdata,{recursive:true}).some(x=>x.endsWith('invite.json')),false);
}

async function main() {
  const {base,token,root,project,artifacts}=JSON.parse(fs.readFileSync(0,'utf8'));
  assert.match(base,/^http:\/\/127\.0\.0\.1:\d+$/);
  const browser=await chromium.launch({executablePath:process.env.LOOM_BROWSER_EXECUTABLE,headless:true});
  const errors=[];
  try {
    const p=await browser.newPage({viewport:{width:1380,height:900}});
    p.setDefaultTimeout(18000);
    p.on('pageerror',e=>errors.push(e.message));
    const shot=async name=>{if(artifacts)await p.screenshot({animations:'disabled',path:path.join(artifacts,name+'.png')})};
    await p.goto(base+'/webui/#view=workspaces');
    await p.locator('#connection-button').click();
    await p.locator('#token-input').fill(token);
    await p.locator('#credential-save').click();
    await p.locator('#credential-dialog').waitFor({state:'hidden'});
    if(!p.url().includes('view=workspaces')) await p.goto(base+'/webui/#view=workspaces');
    await p.locator('#device-agent').selectOption('assistant');
    await p.locator('#device-add').click();
    await p.locator('#device-status[data-state=waiting], #device-status[data-state=error]').waitFor();
    const status=p.locator('#device-status');
    assert.equal(await status.getAttribute('data-state'),'waiting',await status.innerText());
    const cmd=await p.locator('#device-command').inputValue();
    assert(!cmd.includes(token) && cmd.includes(base+'/api/oi/downloads/') && !cmd.includes('\n'));
    await join(cmd,root,project);
    console.log('PASS Windows PowerShell 5.1 downloaded and verified the bundle, confirmed local permissions');
    await p.locator('#device-status[data-state=ready], #device-status[data-state=error]').waitFor({timeout:35000});
    assert.equal(await status.getAttribute('data-state'),'ready',await status.innerText());
    await p.locator('.ws-host').filter({hasText:'deskone'}).locator('.ws-card').first().waitFor();
    await shot('device-ready');
    await p.locator('#device-new-session').click();
    const dialog=p.locator('#new-session-dialog');
    const target=dialog.locator('.cap-row[data-kind=workspace]').filter({hasText:'deskone'})
      .locator(':scope > .cap-line input[data-col=select]');
    await target.waitFor();
    assert(!await target.isChecked());
    await target.check();
    await shot('device-session');
    const created=p.waitForResponse(r=>r.url()===base+'/api/sessions' && r.request().method()==='POST');
    await p.locator('#new-session-create').click();
    const res=await created;
    assert(res.ok());
    const session=await res.json();
    assert.equal(session.agent_id,'assistant');
    assert.deepEqual(errors,[]);
    console.log('SESSION '+session.id);
  } finally { await browser.close() }
}
main().catch(e=>{console.error(e.message);process.exitCode=1});
