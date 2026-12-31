import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import test from "node:test";
import vm from "node:vm";
import { gunzipSync } from "node:zlib";

const source = stripTypeScriptTypes(readFileSync(new URL("../web/src/preferences.ts", import.meta.url), "utf8")).replace(/^export /gm, "");
function preferences(storage) {
  const context = vm.createContext({ localStorage: storage });
  vm.runInContext(source, context);
  return (expression) => vm.runInContext(expression, context);
}

test("missing, malformed and blocked storage preserve working defaults", () => {
  for (const storage of [
    { getItem: () => null },
    { getItem: () => "unexpected" },
    { getItem() { throw new Error("blocked"); }, setItem() { throw new Error("blocked"); } },
  ]) {
    const run = preferences(storage);
    assert.equal(run('readPreference(macCursorKey, macCursorModes, "always")'), "always");
    assert.equal(run('readStreamOptions().quality'), "auto");
    assert.doesNotThrow(() => run('saveStreamOptions("14", "90")'));
  }
});

test("explicit preferences round-trip without changing transport settings", () => {
  const saved = new Map();
  const run = preferences({ getItem: (key) => saved.get(key), setItem: (key, value) => saved.set(key, value) });
  run('savePreference(macCursorKey, "system"); saveStreamOptions("14", "90")');
  assert.equal(run('readPreference(macCursorKey, macCursorModes, "always")'), "system");
  assert.equal(run('readStreamOptions().fps'), "90");
  assert.equal(run('readStreamOptions().quality'), "14");
  assert.equal(saved.size, 3);
});

test("follows the first supported browser language", () => {
  const run = preferences({});
  assert.equal(run('resolveLanguage(["fr-FR", "zh-TW"])'), "zh");
  assert.equal(run('resolveLanguage(["en-US", "zh-CN"])'), "en");
  assert.equal(run('resolveLanguage(["ja-JP"])'), "en");
});

test("precompressed embedded assets exactly match the production frontend", () => {
  for (const name of ["app.js", "style.css", "audio-worker.js", "audio-worklet.js"]) {
    const raw = readFileSync(new URL(`../web/dist/${name}`, import.meta.url));
    const compressed = readFileSync(new URL(`../web/dist/${name}.gz`, import.meta.url));
    assert.deepEqual(gunzipSync(compressed), raw);
    assert.ok(compressed.length < raw.length);
  }
  const notices = readFileSync(new URL("../web/dist/NOTICE.frontend.txt", import.meta.url), "utf8");
  for (const dependency of ["react@", "react-dom@", "@headlessui/react@", "lucide-react@", "i18next@", "react-i18next@"]) assert.ok(notices.includes(dependency));
});
