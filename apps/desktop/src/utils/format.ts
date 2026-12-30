import type { DaemonStatusSnapshot } from "../types";

export function formatPairCode(code: string): string {
  const digits = code.replace(/\s+/g, "");
  if (digits.length === 6) return `${digits.slice(0, 3)} ${digits.slice(3)}`;
  return code || "------";
}

export function formatBytes(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
}

export function buildHostNameMap(
  snapshot: DaemonStatusSnapshot,
  localFallback: string
): Record<string, string> {
  const map: Record<string, string> = {
    [snapshot.host_id || "local"]: snapshot.host_name || localFallback,
  };
  for (const p of snapshot.peers) map[p.host_id] = p.host_name;
  for (const k of snapshot.known_peers ?? []) {
    if (!map[k.host_id]) map[k.host_id] = k.host_name;
  }
  return map;
}
