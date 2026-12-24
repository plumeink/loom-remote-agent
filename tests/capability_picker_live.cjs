'use strict';

// Feed an isolated, disposable Agent via stdin: {url, token, agent, hostA,
// hostB, workspace, outDir?}. The caller may use the resulting Session for
// real inference. No interception or direct writes via the admin API.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { chromium } = require('playwright');

async function run({url, token, agent, hostA, hostB, workspace, outDir}) {
  const origin = new URL(url).origin;
  const browser = await chromium.launch({channel:process.env.PLAYWRIGHT_CHANNEL || 'msedge'});
  const page = await browser.newPage({viewport:{width:1280,height:850}});
  page.setDefaultTimeout(12000);
  const errors = [];
  page.on('pageerror', e => errors.push(e.message));
  const click = css => page.locator(css).click();
  const read = async resource => {
    const response = await page.request.get(origin + '/api/' + resource,
      {headers:{Authorization:'Bearer ' + token}});
    assert.ok(response.ok(), resource + ' HTTP ' + response.status());
    return response.json();
  };
  const save = async (selector, resource, method = 'PATCH') => {
    const [response] = await Promise.all([
      page.waitForResponse(r => new URL(r.url()).pathname === '/api/' + resource && r.request().method() === method),
      click(selector),
    ]);
    assert.ok(response.ok(), resource + ' HTTP ' + response.status());
    return response.json();
  };
  const picker = page.locator('dialog[open] .cap-picker');
  const group = async view => {
    await picker.locator('.cap-view[data-view=' + view + ']').click();
    await picker.locator('.cap-view[data-view=' + view + '][aria-pressed=true]').waitFor();
  };
  const capture = async name => {
    assert.ok(await picker.evaluate(p => {
      const form = p.closest('form');
      return p.scrollWidth <= p.clientWidth + 1 && form.scrollWidth <= form.clientWidth + 1;
    }), 'horizontal overflow ' + name);
    if (outDir) {
      await picker.evaluate(p => {
        for (let n = p; n && n.tagName !== 'DIALOG'; n = n.parentElement) n.scrollTop = 0;
      });
      fs.mkdirSync(outDir, {recursive:true});
      await page.screenshot({path:path.join(outDir, name + '.png')});
    }
  };
  const rows = (...parts) => picker.locator('.cap-row' + parts.join(''));
  const row = (host, app) => {
    const target = rows('[data-host=' + JSON.stringify(host) + ']');
    if (app === 'workspace') return target.and(rows('[data-kind=workspace]')).filter({hasText:workspace});
    return target.and(rows('[data-app*="browser" i]'));
  };
  const top = (item, column) => item.locator(':scope > .cap-line input[data-col=' + column + ']');
  const status = box => box.evaluate(b => b.indeterminate ? 'some' : b.checked ? 'all' : 'none');
  const choose = async (item, column, check) => {
    const box = top(item, column);
    if (await status(box) === 'some') await box.click();
    if (await box.isChecked() !== check) await box.click();
    assert.equal(await status(box),check ? 'all' : 'none');
  };
  const agentPath = 'agents/' + encodeURIComponent(agent);
  try {
    await page.goto(origin + '/webui/#agent=' + encodeURIComponent(agent));
    await click('#connection-button');
    await page.fill('#token-input',token);
    await page.uncheck('#remember-device');
    await click('#credential-save');
    await page.locator('#credential-dialog').waitFor({state:'hidden'});
    const add = page.locator('.agent-new-session[data-agent-id=' + JSON.stringify(agent) + ']');
    await add.waitFor({state:'attached'});
    await add.locator('..').locator('.agent-access').click();
    await click('#as-tab-workspaces');
    await picker.locator('.cap-view[data-view=app][aria-pressed=true]').waitFor();
    const browserA = row(hostA,'browser'), projectA = row(hostA,'workspace');
    const browserB = row(hostB,'browser'), projectB = row(hostB,'workspace');
    const targets = [browserA,projectA,browserB,projectB];
    const refs = [];
    for (const item of targets) {
      assert.equal(await item.count(),1,'Expected exactly one matching instance/project: ' + item);
      refs.push(await item.getAttribute('data-ref'));
      await choose(item,'allow',true);
      await choose(item,'default',false);
    }
    assert.equal(new Set(refs).size,4);
    await choose(browserA,'default',true);
    await picker.locator('.cap-search').fill('read_file');
    assert.equal(await browserA.count(),0);
    await group('host');
    const readBox = projectB.locator('[data-action="read_file"] input[data-col=default]');
    await readBox.click();
    await picker.locator('.cap-search').fill('');
    await group('app');
    assert.equal(await status(top(browserA,'default')),'all');
    assert.equal(await status(top(projectB,'default')),'some');
    await capture('agent-by-app');
    await group('host');
    await page.setViewportSize({width:375,height:790});
    await capture('agent-by-host');
    await page.setViewportSize({width:1280,height:850});
    await save('#desk-form button[type=submit]',agentPath);
    await page.locator('#desk-dialog').waitFor({state:'hidden'});
    const saved = await read(agentPath);
    assert.ok(refs.every(ref => saved.allowed_selection.some(item => item.ref === ref && !item.actions)));
    const defaults = saved.default_selection;
    assert.ok(defaults.some(x=>x.ref === refs[0] && !x.actions));
    assert.ok(defaults.some(x=>x.ref === refs[3] && x.actions?.length === 1));
    assert.ok(!defaults.some(x=>[refs[1],refs[2]].includes(x.ref)));

    await add.click();
    await picker.locator('.cap-view[data-view=app][aria-pressed=true]').waitFor();
    assert.equal(await status(top(browserA,'select')),'all');
    assert.equal(await status(top(projectB,'select')),'some');
    await group('host');
    assert.ok(await projectB.locator('[data-action="read_file"] input[data-col=select]').isChecked());
    await choose(browserB,'select',true);
    await group('app');
    await capture('session-new');
    const {id} = await save('#new-session-create','sessions','POST');
    const created = await read('sessions/' + id);
    assert.ok(created.selection.some(item=>item.ref === refs[2] && !item.actions));
    assert.ok(!created.selection.some(item=>item.ref === refs[1]));
    await page.waitForFunction(s => location.hash.includes(s),id);
    await click('#workspace-select');
    await picker.locator('.cap-view[data-view=app][aria-pressed=true]').waitFor();
    await choose(projectA,'select',true);
    await group('host');
    await choose(projectB,'select',true);
    await picker.locator('.cap-review').click();
    await page.setViewportSize({width:375,height:790});
    await capture('session-edit');
    await save('#new-session-create','sessions/' + id);
    const {selection} = await read('sessions/' + id);
    assert.ok(refs.every(ref=>selection.some(x=>x.ref === ref && !x.actions)));
    assert.deepEqual((await read(agentPath)).default_selection, defaults);
    assert.deepEqual(errors,[]);
    return {session:id,selection};
  } catch (error) {
    const notes = await page.locator('.desk-form-error:visible, #new-session-hint:visible, #credential-error:visible').allTextContents();
    if (notes.length || errors.length) console.error([...errors,...notes].join(' / '));
    throw error;
  } finally { await browser.close(); }
}

if (require.main === module) run(JSON.parse(fs.readFileSync(0,'utf8'))).then(result =>
  console.log(JSON.stringify(result)), error => {console.error(error);process.exitCode = 1;});
module.exports = run;
