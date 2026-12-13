// Run against a disposable demo root: ARKE_WEB_URL=http://127.0.0.1:3000 node web/test_browser.cjs
const { chromium } = require("playwright");
const assert = require("node:assert/strict");
(async () => {
  const browser = await chromium.launch({
    headless: true,
    executablePath: process.env.CHROMIUM_PATH || "/usr/bin/chromium",
    args: ["--no-sandbox"],
  });
  try {
    const page = await browser.newPage({
      viewport: { width: 1440, height: 960 },
    });
    const errors = [];
    page.on("pageerror", (e) => errors.push(e.message));
    await page.goto(process.env.ARKE_WEB_URL || "http://127.0.0.1:3000");
    await page
      .locator(".file .name")
      .filter({ hasText: /^Project notes.txt$/ })
      .waitFor();
    await page.getByText("Project notes.txt", { exact: true }).click();
    await page.keyboard.press("Space");
    await page.locator("#preview-body pre").waitFor();
    assert.match(await page.locator("#preview-body").innerText(), /Arke Web/);
    await page.locator("#preview-close").click();
    await page.locator("#split").click();
    assert.equal(await page.locator(".pane").count(), 2);
    await page
      .locator(".pane")
      .first()
      .getByText("Documents", { exact: true })
      .dblclick();
    await page
      .locator(".pane")
      .first()
      .getByText("Welcome.md", { exact: true })
      .waitFor();
    await page
      .locator(".pane")
      .first()
      .getByText("Welcome.md", { exact: true })
      .click();
    await page.locator("#copy").click();
    await page
      .locator(".pane")
      .nth(1)
      .locator(".contents")
      .click({ position: { x: 20, y: 300 } });
    await page.locator("#paste").click();
    await page
      .locator(".pane")
      .nth(1)
      .getByText("Welcome.md", { exact: true })
      .waitFor();
    await page
      .locator(".pane")
      .nth(1)
      .getByText("Welcome.md", { exact: true })
      .click();
    page.once("dialog", (d) => d.accept("Renamed.md"));
    await page.locator("#rename").click();
    const copied = page
      .locator(".pane")
      .nth(1)
      .getByText("Renamed.md", { exact: true });
    await copied.waitFor();
    await copied.click();
    page.once("dialog", (d) => d.accept());
    await page.locator("#delete").click();
    await copied.waitFor({ state: "hidden" });
    await page
      .locator("#jobs")
      .getByRole("button", { name: "元に戻す" })
      .first()
      .click();
    await copied.waitFor();
    await page
      .locator("#upload-input")
      .setInputFiles({
        name: "Browser-upload.txt",
        mimeType: "text/plain",
        buffer: Buffer.from("uploaded by browser"),
      });
    await page
      .locator(".pane")
      .nth(1)
      .getByText("Browser-upload.txt", { exact: true })
      .waitFor();
    await page.locator("#theme").click();
    assert.equal(await page.locator("body.dark").count(), 1);
    await page.locator("#view").click();
    assert.equal(await page.locator(".contents.grid").count(), 2);
    await page.locator("#new-tab").click();
    assert.equal(await page.locator(".tab").count(), 2);
    await page
      .locator(".file .name")
      .filter({ hasText: /^Project notes.txt$/ })
      .waitFor();
    await page.locator("input[type=search]").first().fill("Project");
    await page.waitForFunction(
      () => document.querySelectorAll(".file").length === 1,
    );
    assert.equal(await page.locator(".file").count(), 1);
    await page.screenshot({
      path: "/tmp/arke-web-desktop.png",
      fullPage: true,
    });
    await page.setViewportSize({ width: 390, height: 844 });
    assert.equal(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
      true,
    );
    await page.screenshot({ path: "/tmp/arke-web-mobile.png", fullPage: true });
    assert.deepEqual(errors, []);
    console.log(
      "Browser checks passed: browsing, preview, split, copy, tabs, search, theme, grid, mobile.",
    );
  } finally {
    await browser.close();
  }
})().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
