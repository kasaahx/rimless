export type DaemonLink = "unknown" | "online" | "offline";
export type DaemonStatus = { link: DaemonLink; failures: number };

export function failedPoll(current: DaemonStatus): DaemonStatus {
  const failures = Math.min(current.failures + 1, 2);
  return { link: failures === 2 ? "offline" : current.link, failures };
}

// A later slider or preset change must reach the daemon after earlier writes,
// even if the first one fails. Reads and native dialogs stay independent.
export function orderedWrites() {
  let tail = Promise.resolve();
  return function enqueue<T>(write: () => Promise<T>): Promise<T> {
    const result = tail.then(write);
    tail = result.then(() => undefined, () => undefined);
    return result;
  };
}
