// Local reverse proxy. Route each stage of a real browser turn to a known replica.
const assert = require('node:assert/strict');
const http = require('node:http');
const { once } = require('node:events');
const { chromium } = require(process.env.LOOM_PLAYWRIGHT_MODULE || 'playwright');
const [sid, ...pods] = process.argv.slice(2);
assert.equal(pods.length, 3);
assert.ok(pods.every(base => /^http:\/\/127\.0\.0\.1:\d+$/.test(base)));
let index = 0;
let lostC = false;
const seen = new Set();
const proxy = http.createServer((req, res) => {
  const path = req.url.split('?')[0];
  let pod = index++ % (lostC ? 2 : pods.length);
  if (req.method === 'POST' && path === '/api/webui/session') pod = 0;
  if (req.method === 'POST' && path === '/api/events') pod = 1;
  if (path.endsWith('/deliveries')) pod = 2;
  const streaming = path.endsWith('/stream');
  if (streaming) pod = lostC ? 0 : 2;
  const upstream = http.request(pods[pod] + req.url, {
    method: req.method, headers: req.headers, agent: false,
  }, reply => {
    if (reply.statusCode < 300) seen.add(pod + ':' + path.split('/').at(-1));
    res.writeHead(reply.statusCode, reply.headers);
    if (streaming && pod === 0 && req.url.includes('?after=') && reply.statusCode === 200) {
      console.log('resumed from cursor on A');
    }
    reply.on('aborted', () => res.destroy());
    reply.pipe(res);
  });
  res.on('close', () => upstream.destroy());
  upstream.on('error', () => res.destroy());
  req.pipe(upstream);
});

(async () => {
  proxy.listen(0, '127.0.0.1');
  await once(proxy, 'listening');
  const root = 'http://127.0.0.1:' + proxy.address().port + '/webui/';
  const browser = await chromium.launch({
    executablePath: process.env.LOOM_BROWSER_EXECUTABLE || undefined,
  });
  try {
    const context = await browser.newContext();
    context.setDefaultTimeout(20000);
    const page = await context.newPage();
    page.on('pageerror', error => console.error(error.message));
    page.on('response', r => { if (r.status() >= 400) console.error(new URL(r.url()).pathname, r.status()); });
    await page.goto(root);
    await page.locator('#empty-action').click();
    await page.locator('#token-input').fill('user-token');
    await page.locator('#credential-save').click();
    await page.locator('#credential-dialog').waitFor({state: 'hidden'});
    const link = root + '#agent=reader&session=' + encodeURIComponent(sid);
    await page.locator('#agent-list .agent-row[data-agent-id="reader"]').waitFor();
    await page.goto(link);
    await page.reload();
    await page.locator('#session-list .session-button[aria-current]').waitFor({state: 'attached'});
    await page.locator('#prompt:enabled').fill('test replica switch');
    await page.locator('#send').click();
    await page.locator('#messages').getByText('hello', {exact: true}).waitFor();
    lostC = true;
    console.log('first chunk received from C');
    const proof = p => p.locator('#messages').getByText('hello world', {exact: true});
    await proof(page).waitFor();
    for (const stage of ['0:session', '1:events', '2:deliveries', '2:stream', '0:stream']) {
      assert.ok(seen.has(stage), 'missing successful response ' + stage);
    }
    const tab = await context.newPage();
    await tab.goto(link);
    await proof(tab).waitFor();
    assert.equal(await proof(tab).count(), 1);
    console.log('PASS Chromium login A, event B, dispatch C, stream C to A, new tab restored one reply');
  } finally {
    await browser.close();
  }
})().catch(error => {
  console.error(error);
  process.exitCode = 1;
}).finally(() => {
  proxy.close();
  proxy.closeAllConnections();
});
