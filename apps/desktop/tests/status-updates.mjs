import assert from "node:assert/strict";
import test from "node:test";
import { failedPoll } from "../src/daemonLink.ts";
import { newerRelease, checkUpdates } from "../src/updates.ts";

test("a repeated React updater call does not double count a failed poll", () => {
  for (const link of ["unknown", "online", "offline"]) {
    const initial = Object.freeze({ link, failures: 0 });
    const next = failedPoll(initial);
    assert.deepEqual(failedPoll(initial), next);
    assert.equal(next.link, link);
    assert.equal(failedPoll(next).link, "offline");
  }
});

const installer = (version, suffix = "arm64.dmg") => ({
  name: `Rimless_${version}_${suffix}`, state: "uploaded", size: 123,
});
const release = (version, suffix) => ({
  tag_name: "v" + version, assets: [installer(version, suffix)],
});

test("only completed installers for this platform qualify", () => {
  const entries = [release("0.3.0"), release("0.4.0", "x64-setup.exe")];
  assert.equal(newerRelease("0.2.0", entries, "mac-arm64"), "v0.3.0");
  assert.equal(newerRelease("0.2.0", entries, "mac-x64"), null);
  assert.equal(newerRelease("0.2.0", entries, "windows-x64"), "v0.4.0");
  entries[1].assets[0].state = "starter";
  assert.equal(newerRelease("0.2.0", entries, "windows-x64"), null);
  entries.push(release("0.4.0", "x64_en-US.msi"), release("0.4.0", "x86_64.dmg"));
  assert.equal(newerRelease("0.2.0", entries, "windows-x64"), "v0.4.0");
  assert.equal(newerRelease("0.2.0", entries, "mac-x64"), "v0.4.0");
});

test("stable ignores betas, beta versions compare numerically, drafts are skipped", () => {
  const releases = [
    { ...release("0.2.0-beta.10"), prerelease: true },
    { ...release("0.2.0-beta.9"), prerelease: true },
    { ...release("1.0.0"), draft: true }, { tag_name: "broken" },
  ];
  assert.equal(newerRelease("0.2.0-beta.3", releases, "mac-arm64"), "v0.2.0-beta.10");
  assert.equal(newerRelease("0.1.0", releases, "mac-arm64"), null);
  releases.push(release("0.2.0"));
  assert.equal(newerRelease("0.2.0-beta.10", releases, "mac-arm64"), "v0.2.0");
  assert.equal(newerRelease("0.2.0", releases, "mac-arm64"), null);
});

test("parallel checks and reopen share one GitHub request", async () => {
  const cache = new Map();
  Object.defineProperty(globalThis, "localStorage", {value: {
    getItem: key => cache.get(key) ?? null,
    setItem: (key, value) => cache.set(key, value),
    removeItem: key => cache.delete(key),
  }});
  let calls = 0;
  globalThis.fetch = async (_, options) => {
    calls++;
    assert.equal(options.credentials, "omit");
    return Response.json([release("0.3.0")]);
  };
  await Promise.all([checkUpdates("0.2.0", "mac-arm64"), checkUpdates("0.2.0", "mac-arm64")]);
  assert.equal(await checkUpdates("0.2.0", "mac-arm64"), "v0.3.0");
  assert.equal(calls, 1);
});
