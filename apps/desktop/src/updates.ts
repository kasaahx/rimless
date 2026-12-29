const releases = "https://api.github.com/repos/kasaahx/rimless/releases";
const day = 24 * 60 * 60 * 1000;

// Rimless publishes stable and beta tags. A stable build never opts into a beta.
function parseVersion(value: string) {
  const match = /^v?(\d+)\.(\d+)\.(\d+)(?:-beta\.(\d+))?$/.exec(value);
  if (!match) return null;
  const parts = match.slice(1, 4).map(Number);
  parts.push(match[4] === undefined ? Infinity : Number(match[4]));
  return parts;
}

function hasInstaller(entry: { tag_name: string; assets?: unknown }, platform: string) {
  const base = "Rimless_" + entry.tag_name.replace(/^v/, "");
  const suffixes: Record<string, string[]> = {
    "mac-arm64": ["_arm64.dmg"],
    "mac-x64": ["_x86_64.dmg"],
    "windows-x64": ["_x64-setup.exe", "_x64_en-US.msi"],
  };
  return Array.isArray(entry.assets) && entry.assets.some((asset) =>
    asset?.state === "uploaded" && asset.size > 0 &&
    suffixes[platform]?.some((suffix) => asset.name === base + suffix)
  );
}

export function newerRelease(current: string, entries: unknown, platform: string): string | null {
  const installed = parseVersion(current);
  if (!installed || !Array.isArray(entries)) return null;
  let best = installed;
  let tag = null;
  for (const entry of entries) {
    if (!entry || entry.draft || typeof entry.tag_name !== "string") continue;
    if (!hasInstaller(entry, platform)) continue;
    const candidate = parseVersion(entry.tag_name);
    if (!candidate || (installed[3] === Infinity && (entry.prerelease || candidate[3] !== Infinity))) continue;
    const first = candidate.findIndex((part, i) => part !== best[i]);
    if (first >= 0 && candidate[first] > best[first]) {
      best = candidate;
      tag = entry.tag_name;
    }
  }
  return tag;
}

let pending: Promise<string | null> | undefined;

export function checkUpdates(current: string, platform: string): Promise<string | null> {
  if (pending) return pending;
  const key = "rimless-update-" + platform + "-" + current;
  const last = Number(localStorage.getItem(key));
  const age = Date.now() - last;
  if (age >= 0 && age < day) {
    return Promise.resolve(localStorage.getItem(key + "-tag"));
  }
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), 8000);
  pending = fetch(releases, {
    credentials: "omit", referrerPolicy: "no-referrer", redirect: "follow", signal: controller.signal,
  }).then(async (response) => {
    if (!response.ok) throw new Error("Release lookup failed");
    const tag = newerRelease(current, await response.json(), platform);
    localStorage.setItem(key, String(Date.now()));
    if (tag) localStorage.setItem(key + "-tag", tag);
    else localStorage.removeItem(key + "-tag");
    return tag;
  }).catch(() => localStorage.getItem(key + "-tag")).finally(() => {
    clearTimeout(timeout);
    pending = undefined;
  });
  return pending;
}
