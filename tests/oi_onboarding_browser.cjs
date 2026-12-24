// Called by oi_onboarding_e2e.py against isolated RA and OIS processes.
const assert = require('node:assert/strict');
const { chromium } = require(process.env.LOOM_PLAYWRIGHT_MODULE || 'playwright');

async function run() {
  const base = process.env.LOOM_BROWSER_BASE;
  const ois = process.env.LOOM_BROWSER_OIS;
  const browser = await chromium.launch({
    headless: true, executablePath: process.env.LOOM_BROWSER_EXECUTABLE || undefined,
  });
  try {
    const page = await browser.newPage();
    await page.goto(base + '/webui/');
    await page.locator('#connection-button').click();
    await page.locator('#token-input').fill('admin-token');
    await page.locator('#credential-save').click();
    const offer = page.locator('#oi-local-offer');
    const target = offer.getByText(ois, {exact: true});
    await target.waitFor();
    const [response] = await Promise.all([
      page.waitForResponse(r => r.url().endsWith('/api/oi/connect') && r.request().method() === 'POST'),
      target.locator('xpath=following-sibling::button[1]').click(),
    ]);
    const initial = await response.json();
    assert.equal(initial.status, 'authorization_required');
    const dialog = page.getByRole('dialog', {name: '授权 Loom OI'});
    const code = await dialog.locator('code').innerText();
    const verifier = page.waitForEvent('popup');
    await dialog.getByRole('link', {name: '打开 OIS 授权页'}).click();
    const approval = await verifier;
    assert.equal(new URL(approval.url()).origin, new URL(ois).origin);
    await approval.locator('[name=admin_token]').fill(process.env.LOOM_BROWSER_OIS_ADMIN);
    await approval.locator('#load').click();
    await approval.locator('[name=user_code]').fill(code);
    await approval.locator('[name=workspaces]').check();
    await approval.locator('#approve').click();
    await dialog.waitFor({state:'hidden'});
    await target.waitFor({state: 'hidden'});
  } finally { await browser.close(); }
}
run().catch(err => { console.error(err); process.exitCode = 1; });
