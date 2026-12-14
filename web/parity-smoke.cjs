// GPUI browser acceptance checks against the disposable web_fixture Parity directory.
const { chromium } = require('playwright');
const assert = require('node:assert/strict');
(async () => {
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH || '/usr/bin/chromium', headless: true,
    args: ['--no-sandbox', '--enable-unsafe-swiftshader', '--use-angle=swiftshader'] });
  const page = await browser.newPage({ viewport: { width: 1440, height: 960 } });
  const replies = [], errors = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('response', async response => {
    if (response.url().endsWith('/api/rpc') && response.ok()) {
      try { replies.push((await response.json()).result); } catch {}
    }
  });
  const pause = () => page.waitForTimeout(400);
  const result = (from, kind, predicate = () => true) => replies.slice(from).find(r => r.Ok?.kind === kind && predicate(r.Ok.data))?.Ok.data;
  const wait = async predicate => {
    const deadline = Date.now() + 30000;
    while (!predicate()) { assert.ok(Date.now() < deadline, 'Timed out waiting for GPUI/service'); await page.waitForTimeout(50); }
    await pause();
  };
  const latest = path => replies.filter(r => r.Ok?.kind === 'listing' && r.Ok.data.path === path).at(-1)?.Ok.data;
  const row = async (name, path = '/Parity', top = 143) => {
    const index = latest(path).entries.findIndex(e => e.name === name);
    assert.ok(index >= 0, `${name} in ${path}`);
    await page.mouse.click(400, top + index * 32); await pause();
  };
  const open = async (name, kind) => {
    const from = replies.length; await row(name); await page.keyboard.press('Space');
    await wait(() => result(from, kind)); return result(from, kind);
  };
  const close = async () => { await page.keyboard.press('Escape'); await pause(); };
  const navigate = async path => {
    const from = replies.length;
    await page.mouse.click(800, 73); await page.keyboard.press('Control+a'); await page.keyboard.type(path); await page.keyboard.press('Enter');
    await wait(() => result(from, 'listing', l => l.path === path));
  };
  try {
    const url = new URL(process.env.ARKE_WEB_URL || 'http://127.0.0.1:3000/'); url.searchParams.set('path', '/Parity');
    // Reset only this disposable fixture's presentation and completed job history.
    const rpc = async command => {
      const response = await page.request.post(new URL('/api/rpc', url).href, { headers: { 'X-Arke-Request': '1' }, data: { version: 1, id: 9000, command } });
      assert.ok(response.ok()); const result = (await response.json()).result; assert.ok(result.Ok, JSON.stringify(result)); return result.Ok.data;
    };
    const preferences = await rpc({ method: 'preferences', params: null });
    preferences.history = [];
    Object.assign(preferences.view, { mode: 'details', sort: 'name', ascending: true, hidden: false });
    await rpc({ method: 'preferences', params: preferences });
    await rpc({ method: 'clear_jobs' });
    await page.context().grantPermissions(['clipboard-read', 'clipboard-write'], { origin: url.origin });
    await page.goto(url.href, { timeout: 120000 });
    await wait(() => latest('/Parity')?.entries.some(e => e.name === 'Pages.pdf'));
    await page.waitForTimeout(600);
    const markdown = await open('Document.md', 'markdown'); assert.ok(markdown.blocks.length > 3);
    await wait(() => result(0, 'image'));
    await page.screenshot({ path: '/tmp/arke-markdown-preview.png' });
    // The preview pane's Select all text and Copy selected text, in a 1440x960 window.
    await page.mouse.click(1157, 111); await pause();
    await page.mouse.click(1276, 111); await pause();
    const copied = await page.evaluate(() => navigator.clipboard.readText());
    assert.ok(copied.includes('Browser Markdown') && copied.includes('Shared parser') && copied.includes('fn main'));
    await page.mouse.dblclick(1090, 154, { delay: 100 }); await pause(); await page.keyboard.press('Control+c'); await pause();
    assert.equal(await page.evaluate(() => navigator.clipboard.readText()), 'Browser');
    await close();
    const source = await open('example.rs', 'preview'); assert.ok(source.marks.length > 0); await close();
    const archive = await open('Archive.zip', 'archive'); assert.ok(archive.items.some(i => i.path === 'source.txt'));
    await page.screenshot({ path: '/tmp/arke-archive-preview.png' }); await close();
    const pdf = await open('Pages.pdf', 'pdf'); assert.equal(pdf.pages, 2);
    let from = replies.length;
    await page.screenshot({ path: '/tmp/arke-pdf-preview.png' });
    await page.mouse.click(1275, 111);
    await wait(() => result(from, 'pdf', p => p.page === 1)); await close();
    await open('Audio.wav', 'media');
    await page.locator('audio').waitFor();
    await page.waitForFunction(() => document.querySelector('audio')?.duration === 2);
    assert.equal(await page.locator('audio').evaluate(a => a.controls), true);
    await page.locator('audio').evaluate(async a => { a.currentTime = 1; await a.play(); a.pause(); });
    await page.screenshot({ path: '/tmp/arke-media-preview.png' }); await close();
    assert.equal(await page.locator('audio').count(), 0);
    // The toolbar, its More menu and the sheets' close button, from a 1440x960 canvas.
    const more = async () => { await page.mouse.click(1411, 73); await pause(); };
    const closeSheet = async () => { await page.mouse.click(1403, 73); await pause(); };
    await row('source.txt'); await more();
    from = replies.length; await page.mouse.click(1260, 140);
    await wait(() => result(from, 'properties', p => p.fields.some(([k]) => k === 'Modified')));
    await page.screenshot({ path: '/tmp/arke-properties.png' });
    // Close properties, then calculate SHA-256 through the original hashing pipeline.
    await closeSheet(); await more();
    from = replies.length; await page.mouse.click(1260, 170);
    await wait(() => result(from, 'properties', p => p.fields.some(([k, v]) => k === 'SHA-256' && v.length === 64)));
    await closeSheet();
    const createdName = `Browser-created-${Date.now()}.txt`;
    page.once('dialog', dialog => dialog.accept(createdName));
    await more(); from = replies.length; await page.mouse.click(1260, 110);
    await wait(() => result(from, 'job_started'));
    const id = result(from, 'job_started');
    await wait(() => result(from, 'jobs', jobs => jobs.some(j => j.id === id && j.state === 'done')));
    await wait(() => latest('/Parity')?.entries.some(e => e.name === createdName));
    await row('source.txt'); await page.keyboard.press('Control+c');
    await navigate('/Parity/Destination');
    const existingNames = new Set(latest('/Parity/Destination').entries.map(e => e.name));
    from = replies.length; await page.mouse.click(1079, 73);
    await wait(() => result(from, 'copy_plan', p => p.conflicts.length === 1));
    await page.screenshot({ path: '/tmp/arke-conflict-panel.png' });
    await page.mouse.click(315, 168);
    await wait(() => result(from, 'job_started'));
    await wait(() => latest('/Parity/Destination')?.entries.some(e => e.name.startsWith('source (') && !existingNames.has(e.name)));
    await navigate('/Parity');
    const settings = async () => { await page.mouse.click(66, 935); await pause(); };
    await settings();
    from = replies.length; await page.mouse.click(481, 276);
    await wait(() => result(from, 'preferences', p => p.session.length === 2));
    from = replies.length; await page.keyboard.press('Control+w');
    await wait(() => result(from, 'preferences', p => p.session.length === 1));
    from = replies.length; await page.keyboard.press('Control+Shift+t');
    await wait(() => result(from, 'preferences', p => p.session.length === 2));
    from = replies.length; await page.mouse.click(529, 112);
    await wait(() => result(from, 'preferences', p => p.view.mode === 'icons'));
    await settings();
    await page.screenshot({ path: '/tmp/arke-icon-grid.png' });
    await page.setViewportSize({ width: 390, height: 844 }); await pause();
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
    await page.screenshot({ path: '/tmp/arke-parity-mobile.png' });
    await page.setViewportSize({ width: 1440, height: 960 }); await pause();
    await settings();
    from = replies.length; await page.mouse.click(593, 112);
    await wait(() => result(from, 'preferences', p => p.view.mode === 'photos'));
    await settings();
    await page.screenshot({ path: '/tmp/arke-photo-wall.png' });
    from = replies.length; await page.keyboard.press('Home'); await page.keyboard.press('Space');
    await wait(() => result(from, 'listing', listing => listing.path === '/Parity/Destination'));
    await close();
    assert.deepEqual(errors, []);
    assert.ok(!replies.some(r => r.Err), JSON.stringify(replies.filter(r => r.Err)));
    console.log('Passed: Markdown/images, syntax, archive, paged PDF, audio seek/cleanup, shared native text selection and clipboard, tab duplicate/close/reopen, properties, SHA-256, new file, conflict resolution, persisted icon view, native photo masonry/navigation and mobile layout.');
  } catch (error) {
    await page.screenshot({ path: '/tmp/arke-parity-failure.png' });
    throw error;
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
