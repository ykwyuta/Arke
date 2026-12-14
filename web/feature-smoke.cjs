// Real GPUI input against the disposable Rust web_fixture example. See README.md.
const { chromium } = require('playwright');
const assert = require('node:assert/strict');
(async () => {
  assert.ok(process.env.ARKE_TEST_DAV && process.env.ARKE_TEST_SFTP, 'Supply the fixture server URLs');
  const browser = await chromium.launch({
    executablePath: process.env.CHROMIUM_PATH || '/usr/bin/chromium', headless: true,
    args: ['--no-sandbox', '--enable-unsafe-swiftshader', '--use-angle=swiftshader'],
  });
  const page = await browser.newPage({ viewport: { width: 1440, height: 960 } });
  const replies = [], errors = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('response', async response => {
    if (response.url().endsWith('/api/rpc') && response.ok()) {
      try { const reply = await response.json(); replies.push(reply.result); } catch {}
    }
  });
  const pause = () => page.waitForTimeout(350);
  const wait = async predicate => {
    const deadline = Date.now() + 30000;
    while (!predicate()) { assert.ok(Date.now() < deadline, 'Timed out waiting for GPUI/service result'); await page.waitForTimeout(50); }
    await pause();
  };
  const result = (from, kind, predicate = () => true) => replies.slice(from).find(reply => reply.Ok?.kind === kind && predicate(reply.Ok.data))?.Ok.data;
  const openRow = async (y, kind, predicate) => {
    const from = replies.length;
    await page.mouse.click(400, y); await pause(); await page.keyboard.press('Space');
    await wait(() => result(from, kind, predicate));
    return result(from, kind, predicate);
  };
  const close = async () => { await page.keyboard.press('Escape'); await pause(); };
  const fill = async (y, value) => {
    await page.mouse.click(700, y); await page.keyboard.press('Control+a'); await page.keyboard.type(value); await pause();
  };
  try {
    await page.goto(process.env.ARKE_WEB_URL || 'http://127.0.0.1:3000/', { timeout: 120000 });
    await wait(() => result(0, 'listing', data => data.path === '/'));
    // Rows, the preview pane's controls and the connection sheet, from a 1440x960 canvas.
    await page.mouse.click(400, 175); await pause(); await page.keyboard.press('Enter');
    await wait(() => result(0, 'listing', data => data.path === '/Features'));
    await openRow(175, 'office', data => data.format === 'document');
    await page.screenshot({ path: '/tmp/arke-web-office.png' });
    await close();
    await openRow(239, 'office', data => data.format === 'workbook');
    let from = replies.length;
    await page.mouse.click(1195, 111);
    await wait(() => result(from, 'office', data => data.format === 'workbook' && data.data.index === 1));
    assert.equal(result(from, 'office').data.sheet.rows[0][0].text, '42');
    await page.screenshot({ path: '/tmp/arke-web-workbook.png' });
    await close();
    await openRow(207, 'office', data => data.format === 'presentation');
    await page.mouse.click(1255, 111); await pause();
    await page.screenshot({ path: '/tmp/arke-web-slides.png' });
    await close();
    const photo = await openRow(143, 'image');
    assert.ok(photo.png.length > 1000);
    await page.screenshot({ path: '/tmp/arke-web-raw.png' });
    await close();
    const connect = async (label, url, ssh) => {
      await page.mouse.click(80, 173); await pause();
      await fill(112, label); await fill(152, url); await fill(192, 'arke'); await fill(232, 'correct horse');
      from = replies.length;
      await page.mouse.click(989, 269);
      await wait(() => result(from, 'connected') || result(from, 'host_key'));
      if (result(from, 'host_key')) {
        assert.ok(ssh);
        await page.screenshot({ path: '/tmp/arke-web-ssh-key.png' });
        await page.mouse.click(369, 401);
        await wait(() => result(from, 'connected'));
      }
      const connection = result(from, 'connected');
      await wait(() => result(from, 'listing', data => data.path === connection.path && data.entries.some(entry => entry.name === 'Remote.docx')));
      return connection;
    };
    const ssh = await connect('Browser SFTP', process.env.ARKE_TEST_SFTP, true);
    await openRow(143, 'office', data => data.format === 'document');
    await close();
    const dav = await connect('Browser WebDAV', process.env.ARKE_TEST_DAV, false);
    assert.notEqual(ssh.id, dav.id);
    await openRow(143, 'office', data => data.format === 'document');
    await close();
    await page.mouse.click(80, 173); await pause();
    await page.screenshot({ path: '/tmp/arke-web-saved-connections.png' });
    await page.setViewportSize({ width: 390, height: 844 }); await pause();
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
    await page.screenshot({ path: '/tmp/arke-web-connections-mobile.png' });
    await page.setViewportSize({ width: 1440, height: 960 }); await pause();
    // Disconnect, edit/reconnect and remove through the saved-location controls.
    from = replies.length;
    await page.mouse.click(1328, 354);
    await wait(() => result(from, 'connections', data => data.some(entry => entry.id === ssh.id && !entry.connected)));
    await page.mouse.click(1220, 354); await pause();
    await fill(232, 'correct horse');
    from = replies.length;
    await page.mouse.click(989, 269);
    await wait(() => result(from, 'connected', data => data.id === ssh.id));
    await page.mouse.click(80, 173); await pause();
    from = replies.length;
    await page.mouse.click(1395, 416);
    await wait(() => result(from, 'connections', data => !data.some(entry => entry.id === dav.id)));
    from = replies.length;
    await page.mouse.click(1395, 354);
    await wait(() => result(from, 'connections', data => data.length === 0));
    assert.deepEqual(errors, []);
    assert.ok(!replies.some(reply => reply.Err), JSON.stringify(replies.filter(reply => reply.Err)));
    console.log('Passed: Office document/sheets/slides, RAW, SSH key confirmation, SFTP/WebDAV forms and remote Office previews, disconnect/reconnect/remove and mobile layout.');
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
