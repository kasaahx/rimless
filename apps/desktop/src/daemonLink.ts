export type DaemonLink = "unknown" | "online" | "offline";
export type DaemonStatus = { link: DaemonLink; failures: number };

export function failedPoll(current: DaemonStatus): DaemonStatus {
  const failures = Math.min(current.failures + 1, 2);
  return { link: failures === 2 ? "offline" : current.link, failures };
}
