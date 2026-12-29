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

test("stable ignores betas, beta versions compare numerically, drafts are skipped", () => {
  const releases = [
    { tag_name: "v0.2.0-beta.10", prerelease: true },
    { tag_name: "v0.2.0-beta.9", prerelease: true },
    { tag_name: "v1.0.0", draft: true }, { tag_name: "broken" },
  ];
  assert.equal(newerRelease("0.2.0-beta.3", releases), "v0.2.0-beta.10");
  assert.equal(newerRelease("0.1.0", releases), null);
  releases.push({ tag_name: "v0.2.0" });
  assert.equal(newerRelease("0.2.0-beta.10", releases), "v0.2.0");
  assert.equal(newerRelease("0.2.0", releases), null);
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
    return Response.json([{ tag_name: "v0.3.0" }]);
  };
  await Promise.all([checkUpdates("0.2.0"), checkUpdates("0.2.0")]);
  assert.equal(await checkUpdates("0.2.0"), "v0.3.0");
  assert.equal(calls, 1);
});
