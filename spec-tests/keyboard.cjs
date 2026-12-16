// Opt-in only on an isolated, unlocked test desktop. Use the real viewer, host
// and foreground edit control. The mobile browser context cannot certify a phone IME.
const assert = require('node:assert/strict');
const { spawn } = require('node:child_process');
const { randomBytes } = require('node:crypto');
const { once } = require('node:events');
const { createServer } = require('node:net');
const { resolve } = require('node:path');
const { createInterface } = require('node:readline');
const { test } = require('node:test');
const { setTimeout: sleep } = require('node:timers/promises');
const { chromium, devices } = require('playwright-core');

async function until(predicate, description, timeout = 10000) {
  const deadline = Date.now() + timeout;
  while (!await predicate()) {
    if (Date.now() > deadline) throw new Error(description);
    await sleep(50);
  }
}

test('PC keys and mobile IME commits reach the native editor exactly once', { timeout: 75000 }, async t => {
  const windows = process.platform === 'win32';
  assert.ok(windows || process.platform === 'darwin', 'requires Windows or macOS');
  const executablePath = process.env.LRD_TEST_BROWSER;
  const browser = await chromium.launch({ headless: true, ...(executablePath
    ? { executablePath } : { channel: windows ? 'msedge' : 'chrome' }) });
  t.after(() => browser.close());

  // A signed macOS application launched by LaunchServices has its own TCC
  // identity. Reuse that dedicated test listener without changing permissions.
  let port = Number(process.env.LRD_TEST_PORT);
  const external = process.env.LRD_TEST_PORT !== undefined;
  const password = external ? process.env.LRD_TEST_PASSWORD : randomBytes(24).toString('hex');
  const username = external ? process.env.LRD_TEST_USER : 'keyboard-qa';
  assert.ok(username && password, 'missing credentials for the test listener');
  if (!external) {
    const socket = createServer().listen(0, '127.0.0.1');
    await once(socket, 'listening');
    port = socket.address().port;
    await new Promise(done => socket.close(done));
  }
  assert.ok(Number.isInteger(port) && port > 0 && port <= 65535);
  const url = 'http://127.0.0.1:' + port;
  if (!external) {
    const binary = resolve(process.env.LRD_TEST_BINARY || 'target/debug/lightos-remoted' + (windows ? '.exe' : ''));
    const host = spawn(binary, ['serve', '--listen', '127.0.0.1', '--port', String(port), '--fps', '5'], {
      env: { ...process.env, LIGHTOS_REMOTE_DESKTOP_AUTH_USER: username,
        LIGHTOS_REMOTE_DESKTOP_AUTH_PASSWORD: password },
      stdio: 'ignore',
    });
    t.after(() => { host.kill(); });
    await until(async () => {
      assert.ok(host.exitCode === null, 'standalone host exited');
      return fetch(url, { method: 'HEAD' }).then(() => true, () => false);
    }, 'host failed to listen');
  }

  const field = windows ? spawn('python', ['-u', 'spec-tests/keyboard_target.py'])
    : spawn('swift', ['spec-tests/keyboard_target.swift']);
  t.after(() => { field.kill(); });
  field.stderr.pipe(process.stderr, { end: false });
  let contents, lastFocus = 0, clicked = false;
  createInterface({ input: field.stdout }).on('line', line => {
    const observed = JSON.parse(line);
    if (observed?.click === true) { clicked = true; return; }
    contents = observed;
    lastFocus = Date.now();
  });
  function checkFocus() {
    assert.ok(field.exitCode === null && Date.now() - lastFocus < 300, 'test field lost focus');
  }
  async function expectText(expected) {
    await until(() => { checkFocus(); return contents === expected; }, 'unexpected editor contents', 3500);
    await sleep(250);
    checkFocus();
    assert.equal(contents, expected);
  }
  await until(() => {
    assert.ok(field.exitCode === null, 'test editor exited before gaining focus');
    return contents === '';
  }, 'unable to focus native editor', 20000);

  async function viewer(mobile, action) {
    const context = await browser.newContext({
      ...(mobile ? devices['Pixel 7'] : {}),
      httpCredentials: { username, password },
    });
    try {
      const page = await context.newPage();
      page.setDefaultTimeout(10000);
      await page.goto(url);
      // A preview can precede the native mode change. Use the same
      // readiness signal as the viewer, without fixed startup sleeps.
      await page.locator('#desktop[aria-busy="false"]:not([inert])').waitFor({ state: 'visible' });
      await page.locator('.session-loading').waitFor({ state: 'detached' });
      checkFocus();
      if (mobile) {
        await page.locator('#tab-keyboard').tap();
        await page.locator('#mobile-input:focus').waitFor({ state: 'attached' });
      } else {
        await page.locator('#desktop').hover();
        await page.locator('#desktop').focus();
      }
      checkFocus();
      await action(page);
    } finally {
      await context.close();
    }
  }

  await viewer(false, async page => {
    if (windows) {
      checkFocus();
      await page.locator('#desktop').click({ timeout: 2800 });
      await until(() => clicked, 'native editor received no mouse press', 3000);
    }
    for (const key of ['Digit7', 'Digit3', 'Backspace']) {
      checkFocus();
      await page.keyboard.press(key);
    }
    await expectText('7');
  });
  await viewer(true, async page => {
    for (const value of ['b', 'c', 'Q', '!']) {
      checkFocus();
      await page.keyboard.insertText(value);
    }
    const ime = await page.context().newCDPSession(page);
    await ime.send('Input.imeSetComposition', { text: 'shouji', selectionStart: 6, selectionEnd: 6 });
    await expectText('7bcQ!');
    checkFocus();
    await page.keyboard.insertText('手机');
    await page.keyboard.insertText(' 9');
    await expectText('7bcQ!手机 9');
  });
  await viewer(false, async page => {
    checkFocus();
    await page.keyboard.press('Digit4');
    await expectText('7bcQ!手机 94');
  });
});
