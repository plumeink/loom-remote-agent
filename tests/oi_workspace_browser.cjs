// Invoked by oi_workspace_e2e.py against the live Harness, OIS and OIC.
const assert = require('node:assert/strict');
const { chromium } = require(process.env.LOOM_PLAYWRIGHT_MODULE || 'playwright');

function required(name) {
  assert.ok(process.env[name], 'Missing ' + name);
  return process.env[name];
}

async function login(page, token) {
  await page.goto(new URL('/webui/', required('LOOM_BROWSER_BASE')).href);
  await page.locator('#connection-button').click();
  await page.locator('#token-input').fill(token);
  await page.locator('#credential-save').click();
  await page.locator('#credential-dialog').waitFor({ state: 'hidden' });
  await page.locator('#settings-button').click();
  await nav(page, 'runs').waitFor();
}

function nav(page, section) {
  return page.locator('#desk-nav [data-section="' + section + '"]');
}

function row(page, name) {
  return page.locator('#desk-content button.desk-row').filter({
    has: page.getByText(name, { exact: true }),
  });
}

async function details(page, name) {
  const box = page.locator('#desk-content details').filter({
    has: page.getByText(name, { exact: true }),
  });
  await box.waitFor();
  if (!(await box.evaluate(element => element.open))) await box.locator('summary').click();
  const text = box.locator('pre');
  await text.waitFor();
  return JSON.parse(await text.innerText());
}

async function trace(page) {
  const runId = required('LOOM_BROWSER_TRACE_RUN');
  const callId = required('LOOM_BROWSER_TRACE_CALL');
  const oiId = required('LOOM_BROWSER_OI_CALL');
  await login(page, 'user-token');
  assert.equal(await nav(page, 'plugins').count(), 0, 'Plugin administration must be hidden for the consumer');
  await nav(page, 'runs').click();
  await row(page, runId).click();
  await row(page, callId).click();
  const call = await details(page, '调用来源与完整记录');
  assert.equal(call.id, callId);
  assert.equal(call.run_id, runId);
  assert.equal(call.oi_call_id, oiId);
  assert.equal(call.binding.instance_ref, required('LOOM_BROWSER_WORKSPACE'));
  assert.equal(call.binding.source.action, 'view_image');
  assert.equal(call.binding.source.channel, 'host-a');
  assert.ok(call.binding_revision);
  const result = await details(page, '结果');
  assert.ok(result.content.some(item => item.type === 'image'), 'The OI result should contain an image');

  // Check the server boundary too: a hidden menu alone cannot enforce permissions.
  const denied = await page.request.get(new URL('/api/plugins/' + required('LOOM_BROWSER_INSTANCE') + '/discovery', page.url()).href, {
    headers: { Authorization: 'Bearer user-token' },
  });
  assert.equal(denied.status(), 403, 'The discovery endpoint must reject the consumer credential');
  console.log('Browser verified the consumer view, tool source, image result and OI call ' + oiId + '.');
}

async function main() {
  const browser = await chromium.launch({ executablePath: process.env.LOOM_BROWSER_EXECUTABLE || undefined });
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 960 } });
    page.setDefaultTimeout(12000);
    const pageErrors = [];
    page.on('pageerror', err => pageErrors.push(err.message));
    await trace(page);
    assert.deepEqual(pageErrors, [], 'Workspace JavaScript errors');
  } finally {
    await browser.close();
  }
}

main().catch(err => {
  console.error(err);
  process.exitCode = 1;
});
