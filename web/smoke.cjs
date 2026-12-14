// Requires Playwright + Chromium. Use a disposable export with Documents/report2.txt,
// Documents/report10.txt and Welcome.txt. See web/README.md.
const { chromium } = require('playwright');
const assert = require('node:assert/strict');
(async () => {
  const browser = await chromium.launch({
    executablePath: process.env.CHROMIUM_PATH || '/usr/bin/chromium', headless: true,
    args: ['--no-sandbox', '--enable-unsafe-swiftshader', '--use-angle=swiftshader'],
  });
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 960 } });
    const errors = [];
    const replies = [];
    page.on('pageerror', error => errors.push(error.message));
    page.on('response', async response => {
      if (response.url().endsWith('/api/rpc') && response.ok()) {
        try { const reply = await response.json(); replies.push(reply.result); } catch {}
      }
    });
    const wait = async predicate => {
      const end = Date.now() + 30000;
      while (!predicate()) {
        assert.ok(Date.now() < end, 'Timed out waiting for a native service result');
        await page.waitForTimeout(50);
      }
    };
    const listing = (path, name) => replies.some(reply => reply.Ok?.kind === 'listing' && reply.Ok.data.path === path && reply.Ok.data.entries.some(entry => entry.name === name));
    await page.goto(process.env.ARKE_WEB_URL || 'http://127.0.0.1:3001/', { timeout: 120000 });
    await wait(() => listing('/', 'Welcome.txt'));
    await page.locator('canvas').waitFor();
    await page.waitForTimeout(300);
    // Coordinates come from a 1440x960 capture of the actual GPUI canvas.
    const root = replies.find(reply => reply.Ok?.kind === 'listing' && reply.Ok.data.path === '/').Ok.data;
    const welcome = root.entries.findIndex(entry => entry.name === 'Welcome.txt');
    await page.mouse.click(400, 143 + welcome * 32);
    await page.waitForTimeout(150);
    await page.keyboard.press('Space');
    await wait(() => replies.some(reply => reply.Ok?.kind === 'preview' && reply.Ok.data.text.includes('Arke')));
    await page.keyboard.press('Escape');
    await page.waitForTimeout(200);
    // Open a directory with the original GPUI double-click path.
    await page.mouse.dblclick(400, 143, { delay: 100 });
    await wait(() => listing('/Documents', 'report2.txt'));
    await page.waitForTimeout(200);
    const latest = replies.filter(reply => reply.Ok?.kind === 'listing' && reply.Ok.data.path === '/Documents').at(-1);
    assert.deepEqual(latest.Ok.data.entries.map(entry => entry.name), ['report2.txt', 'report10.txt']);
    // Native text input and the native search parser.
    await page.mouse.click(720, 24);
    await page.keyboard.type('content:needle');
    await wait(() => replies.some(reply => reply.Ok?.kind === 'search' && !reply.Ok.data.searching && reply.Ok.data.entries.some(entry => entry.name === 'report10.txt')));
    // The browser file goes directly to the native service, without entering WASM memory.
    const upload = page.waitForResponse(response => /\/api\/uploads\/[0-9a-f]+$/.test(response.url()) && response.request().method() === 'POST' && response.status() === 201);
    await page.locator('#arke-upload').setInputFiles({ name: 'Browser-upload.txt', mimeType: 'text/plain', buffer: Buffer.from('browser upload') });
    await upload;
    await page.screenshot({ path: '/tmp/arke-rust-desktop.png', fullPage: true });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.waitForTimeout(200);
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
    await page.screenshot({ path: '/tmp/arke-rust-mobile.png', fullPage: true });
    assert.deepEqual(errors, []);
    console.log('WASM GPUI checks passed: startup, keyboard preview, directory navigation, native sorting/content search, streamed upload and mobile viewport.');
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
