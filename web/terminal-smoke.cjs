// The embedded terminal in a real browser: Playwright + Chromium, against a server started on
// a disposable, empty export (the test writes files there). See web/README.md:
//   ARKE_WEB_URL=http://127.0.0.1:3000/ ARKE_TERMINAL_ROOT=/path/to/export node web/terminal-smoke.cjs
// Linux server with bash as $SHELL, and vi installed.
const { chromium } = require('playwright');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const url = process.env.ARKE_WEB_URL || 'http://127.0.0.1:3000/';
const root = process.env.ARKE_TERMINAL_ROOT;
assert.ok(root, 'ARKE_TERMINAL_ROOT: the export the server was started with');
const file = name => path.join(root, name);
const has = (name, text) => fs.existsSync(file(name)) && fs.readFileSync(file(name), 'utf8').includes(text);
(async () => {
  const browser = await chromium.launch({
    executablePath: process.env.CHROMIUM_PATH || undefined, headless: true,
    args: ['--no-sandbox', '--enable-unsafe-swiftshader', '--use-angle=swiftshader'],
  });
  try {
    const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    await context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: new URL(url).origin });
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    const replies = [];
    page.on('response', async response => {
      if (response.url().endsWith('/api/rpc')) { try { replies.push((await response.json()).result); } catch {} }
    });
    const until = async (predicate, what) => {
      const end = Date.now() + 20000;
      while (!(await predicate())) {
        assert.ok(Date.now() < end, `Timed out: ${what}`);
        await page.waitForTimeout(100);
      }
    };
    await page.goto(url, { timeout: 120000 });
    await until(() => replies.some(reply => reply.Ok?.kind === 'listing'), 'the folder listing');
    await page.waitForTimeout(500);

    // Ctrl+` opens a shell in the current folder and gives it the keyboard.
    await page.keyboard.press('Control+Backquote');
    await until(() => replies.some(reply => reply.Ok?.kind === 'terminal'), 'a terminal');
    await page.waitForTimeout(1000);
    await page.keyboard.type('echo hello-$((6*7)) > typed.txt; stty size > size.txt\n');
    await until(() => has('typed.txt', 'hello-42') && has('size.txt', ' '), 'typed input');
    const [, wide] = fs.readFileSync(file('size.txt'), 'utf8').trim().split(' ').map(Number);

    // Ctrl+C interrupts; arrows recall history; Japanese reaches the shell as text.
    await page.keyboard.type('sleep 30; echo late > late.txt\n');
    await page.waitForTimeout(500);
    await page.keyboard.press('Control+c');
    await page.keyboard.type('echo 日本語 > after.txt\n');
    await until(() => has('after.txt', '日本語'), 'Ctrl+C and Japanese');
    assert.ok(!fs.existsSync(file('late.txt')));
    await page.keyboard.press('ArrowUp');
    await page.keyboard.type('2\n');
    await until(() => has('after.txt2', '日本語'), 'history recall');

    // A full-screen program on the alternate screen.
    await page.keyboard.type('vi full.txt\n');
    await page.waitForTimeout(800);
    await page.keyboard.type('ifrom vi');
    await page.keyboard.press('Escape');
    await page.keyboard.type(':wq\n');
    await until(() => has('full.txt', 'from vi'), 'vi');
    // vi writes before it quits; what is typed until then is its.
    await page.waitForTimeout(1500);

    // Paste comes through the browser's paste event.
    await page.evaluate(() => {
      const data = new DataTransfer();
      data.setData('text/plain', 'echo pasted > pasted.txt');
      document.activeElement.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }));
    });
    await page.keyboard.press('Enter');
    await until(() => has('pasted.txt', 'pasted'), 'paste');

    // Selecting with the mouse and Ctrl+Shift+C copies what is shown.
    await page.keyboard.type('clear; echo select-me-please\n');
    await page.waitForTimeout(600);
    const top = 638;
    await page.mouse.move(264, top);
    await page.mouse.down();
    await page.mouse.move(340, top, { steps: 5 });
    await page.mouse.up();
    await page.keyboard.press('Control+Shift+c');
    await page.waitForTimeout(300);
    assert.match(await page.evaluate(() => navigator.clipboard.readText()), /^select-me/);
    await page.screenshot({ path: '/tmp/arke-terminal.png' });

    // A narrower window gives the shell fewer columns.
    await page.setViewportSize({ width: 900, height: 900 });
    await page.waitForTimeout(800);
    await page.mouse.click(400, 800);
    await page.keyboard.type('stty size > size2.txt\n');
    await until(() => has('size2.txt', ' '), 'resize');
    const [, narrow] = fs.readFileSync(file('size2.txt'), 'utf8').trim().split(' ').map(Number);
    assert.ok(narrow < wide, `${narrow} < ${wide}`);

    // After a reload, the same shell comes back with its screen.
    await page.keyboard.type('MARK=kept\n');
    await page.waitForTimeout(300);
    replies.length = 0;
    await page.reload();
    await until(() => replies.some(reply => reply.Ok?.kind === 'terminals' && reply.Ok.data.length === 1), 'the session list');
    await page.waitForTimeout(1500);
    await page.mouse.click(400, 800);
    await page.keyboard.type('echo $MARK > reload.txt\n');
    await until(() => has('reload.txt', 'kept'), 'the same shell after a reload');

    // Ctrl+` again hides it, giving the keyboard back to the files.
    await page.keyboard.press('Control+Backquote');
    await page.waitForTimeout(300);
    await page.keyboard.type('echo hidden > hidden.txt\n');
    await page.waitForTimeout(500);
    assert.ok(!fs.existsSync(file('hidden.txt')));
    assert.deepEqual(errors, []);
    console.log('Terminal checks passed: typing, Ctrl+C, Japanese, history, vi, paste, selection, resize, reload and hiding.');
  } finally {
    await browser.close();
  }
})().catch(error => { console.error(error); process.exit(1); });
