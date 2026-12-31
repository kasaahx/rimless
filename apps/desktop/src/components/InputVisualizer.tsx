import React, { useEffect, useMemo, useRef, useState } from "react";
import { ArrowRight, Eye, EyeOff, Keyboard, MousePointer2 } from "lucide-react";
import { COPY, type Locale } from "../i18n";
import type { DaemonStatusSnapshot, InputActivitySummary, OsKind } from "../types";
import { displayKeyLabel, isPlainTypingKey } from "../utils/keys";
import { Kbd } from "./AppleControls";

interface InputVisualizerProps {
  locale: Locale;
  snapshot: DaemonStatusSnapshot;
  inTauri: boolean;
  paused: boolean;
  privacyMask: boolean;
  onTogglePrivacyMask: () => void;
  localLabel: string;
  hostNameOf: (id?: string | null) => string;
  onFetchInputActivity: (sinceSeq: number, enableCapture: boolean) => Promise<InputActivitySummary[]>;
  clearToken: number;
}

export const InputVisualizer: React.FC<InputVisualizerProps> = ({
  locale,
  snapshot,
  inTauri,
  paused,
  privacyMask,
  onTogglePrivacyMask,
  localLabel,
  hostNameOf,
  onFetchInputActivity,
  clearToken,
}) => {
  const t = COPY[locale];
  const zh = locale === "zh";
  const peerOsMap = useMemo(() => {
    const map: Record<string, OsKind> = {};
    for (const k of snapshot.known_peers ?? []) map[k.host_id] = k.os;
    for (const p of snapshot.peers) map[p.host_id] = p.os;
    return map;
  }, [snapshot.known_peers, snapshot.peers]);
  const peerOsRef = useRef(peerOsMap);
  peerOsRef.current = peerOsMap;
  const localOsRef = useRef(snapshot.os);
  localOsRef.current = snapshot.os;

  const [showKeyUp, setShowKeyUp] = useState(false);
  const [activity, setActivity] = useState<InputActivitySummary[]>([]);
  const activitySeqRef = useRef(0);
  const appliedBySeqRef = useRef<Map<number, { dx: number; dy: number; count: number }>>(new Map());
  const cursorPosRef = useRef<{ x: number; y: number }>({ x: 0, y: 0 });
  const lastMoveTsRef = useRef(0);
  const privacyMaskRef = useRef(privacyMask);
  privacyMaskRef.current = privacyMask;

  const [trail, setTrail] = useState<Array<{ x: number; y: number }>>([{ x: 0, y: 0 }]);
  const [velocity, setVelocity] = useState({ dx: 0, dy: 0, events: 0 });
  const [pressedButtons, setPressedButtons] = useState<Record<string, number>>({});
  const [scrollImpulse, setScrollImpulse] = useState<{
    dx: number;
    dy: number;
    count: number;
    source: string;
    ts: number;
  } | null>(null);
  const [heldKeys, setHeldKeys] = useState<Record<string, number>>({});

  useEffect(() => {
    setActivity([]);
    setTrail([{ x: 0, y: 0 }]);
    setVelocity({ dx: 0, dy: 0, events: 0 });
    setHeldKeys({});
    setPressedButtons({});
    setScrollImpulse(null);
    appliedBySeqRef.current.clear();
    activitySeqRef.current = 0;
  }, [clearToken]);

  useEffect(() => {
    if (paused) return;
    let cancelled = false;
    let initialSyncDone = false;

    const mergeBatch = (batch: InputActivitySummary[], replayToRadar: boolean) => {
      if (batch.length === 0) return;
      activitySeqRef.current = Math.max(activitySeqRef.current, batch[batch.length - 1].seq);

      const now = Date.now();
      let stepDxSum = 0;
      let stepDySum = 0;
      let stepMoves = 0;

      for (const item of batch) {
        const prev = appliedBySeqRef.current.get(item.seq);
        const stepDx = prev ? item.dx - prev.dx : item.dx;
        const stepDy = prev ? item.dy - prev.dy : item.dy;
        const stepCount = prev ? item.count - prev.count : item.count;
        appliedBySeqRef.current.set(item.seq, { dx: item.dx, dy: item.dy, count: item.count });

        if (!replayToRadar || stepCount <= 0) continue;

        if (item.kind === "mouse_move") {
          stepDxSum += stepDx;
          stepDySum += stepDy;
          stepMoves += stepCount;
        } else if (item.kind === "mouse_button" && item.raw_key) {
          const btn = item.raw_key;
          const holdUntil = item.state === "down" ? now + 220 : now + 140;
          setPressedButtons((p) => ({ ...p, [btn]: Math.max(p[btn] ?? 0, holdUntil) }));
        } else if (item.kind === "scroll") {
          setScrollImpulse({
            dx: stepDx || item.dx,
            dy: stepDy || item.dy,
            count: item.count,
            source: item.source ?? "mouse_wheel",
            ts: now,
          });
        } else if (item.kind === "key" && item.raw_key) {
          const srcOs =
            item.direction === "incoming"
              ? item.peer_host_id
                ? peerOsRef.current[item.peer_host_id]
                : undefined
              : localOsRef.current;
          const label =
            privacyMaskRef.current && isPlainTypingKey(item.raw_key) && !item.rule_name
              ? "•"
              : displayKeyLabel(item.raw_key, srcOs);
          if (item.state === "down") {
            setHeldKeys((p) => ({ ...p, [label]: now }));
          } else {
            setHeldKeys((p) => {
              if (!(label in p)) return p;
              const next = { ...p };
              delete next[label];
              return next;
            });
          }
        }
      }

      if (appliedBySeqRef.current.size > 600) {
        for (const k of [...appliedBySeqRef.current.keys()].slice(0, 200)) {
          appliedBySeqRef.current.delete(k);
        }
      }

      if (replayToRadar && stepMoves > 0) {
        const nx = Math.max(-96, Math.min(96, cursorPosRef.current.x + stepDxSum * 0.35));
        const ny = Math.max(-58, Math.min(58, cursorPosRef.current.y + stepDySum * 0.35));
        cursorPosRef.current = { x: nx, y: ny };
        lastMoveTsRef.current = now;
        setTrail((prev) => [...prev.slice(-36), { x: nx, y: ny }]);
        setVelocity({ dx: Math.round(stepDxSum), dy: Math.round(stepDySum), events: stepMoves });
      }

      setActivity((prev) => {
        const bySeq = new Map<number, InputActivitySummary>();
        for (const p of prev) bySeq.set(p.seq, p);
        for (const b of batch) bySeq.set(b.seq, b);
        return [...bySeq.values()].sort((a, b) => a.seq - b.seq).slice(-200);
      });
    };

    if (!inTauri) {
      const now = Date.now();
      mergeBatch(
        [
          {
            seq: 102,
            timestamp_ms: now - 2800,
            kind: "key",
            direction: "outgoing",
            peer_host_id: "desktop-00000002",
            count: 1,
            dx: 0,
            dy: 0,
            raw_key: "KeyQ",
            mapped_keys: ["AltLeft", "F4"],
            state: "down",
            rule_name: "Quit App: Mac Cmd+Q → Win Alt+F4",
            foreground_app: "chrome.exe",
          },
        ],
        false
      );
      return;
    }

    let inFlight = false;
    const poll = async () => {
      if (cancelled || inFlight) return;
      inFlight = true;
      try {
        const batch = await onFetchInputActivity(activitySeqRef.current, true);
        if (cancelled) return;
        const replay = initialSyncDone;
        initialSyncDone = true;
        mergeBatch(batch, replay);
      } finally {
        inFlight = false;
      }
    };
    void poll();
    const id = window.setInterval(poll, 120);
    return () => {
      cancelled = true;
      window.clearInterval(id);
    };
  }, [inTauri, onFetchInputActivity, paused, clearToken]);

  useEffect(() => {
    const id = window.setInterval(() => {
      const now = Date.now();
      const { x, y } = cursorPosRef.current;
      if ((x !== 0 || y !== 0) && now - lastMoveTsRef.current > 900) {
        cursorPosRef.current = { x: 0, y: 0 };
        lastMoveTsRef.current = now;
        setTrail([{ x: 0, y: 0 }]);
        setVelocity({ dx: 0, dy: 0, events: 0 });
      }
      setPressedButtons((prev) => {
        const entries = Object.entries(prev).filter(([, exp]) => exp > now);
        return entries.length === Object.keys(prev).length ? prev : Object.fromEntries(entries);
      });
      setHeldKeys((prev) => {
        const entries = Object.entries(prev).filter(([, ts]) => now - ts < 3500);
        return entries.length === Object.keys(prev).length ? prev : Object.fromEntries(entries);
      });
      setScrollImpulse((prev) => (prev && now - prev.ts > 1600 ? null : prev));
    }, 90);
    return () => window.clearInterval(id);
  }, []);

  const recentKeys = useMemo(
    () =>
      activity
        .filter((a) => a.kind === "key" && (showKeyUp || a.state === "down"))
        .slice(-26)
        .reverse(),
    [activity, showKeyUp]
  );

  const recentGestures = useMemo(
    () => activity.filter((a) => a.kind === "gesture").slice(-6).reverse(),
    [activity]
  );

  const liveRouteBanner = snapshot.active_target_host_id
    ? {
        tone: "bg-blue-500/12 text-blue-600 dark:text-blue-400",
        text: zh
          ? `发送控制：${localLabel} → ${hostNameOf(snapshot.active_target_host_id)}`
          : `Sending: ${localLabel} → ${hostNameOf(snapshot.active_target_host_id)}`,
      }
    : snapshot.active_source_host_id
    ? {
        tone: "bg-emerald-500/12 text-emerald-700 dark:text-emerald-400",
        text: zh
          ? `接收控制：${hostNameOf(snapshot.active_source_host_id)} → ${localLabel}`
          : `Receiving: ${hostNameOf(snapshot.active_source_host_id)} → ${localLabel}`,
      }
    : {
        tone: "bg-[var(--bg-input)] text-[var(--text-primary)]",
        text: zh ? `本地操作：${localLabel}` : `Local focus: ${localLabel}`,
      };

  const activeHeldList = Object.keys(heldKeys);

  return (
    <div className="flex-1 min-h-0 flex flex-col gap-3">
      <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] px-4 py-2.5 flex flex-wrap items-center justify-between gap-2 text-[12px]">
        <div className="flex flex-wrap items-center gap-2">
          <span
            className={`inline-flex items-center gap-1.5 font-medium px-2.5 py-1 rounded-lg ${liveRouteBanner.tone}`}
          >
            <span className="w-1.5 h-1.5 rounded-full bg-current animate-pulse" />
            {liveRouteBanner.text}
          </span>
          {snapshot.active_foreground_app && (
            <span className="font-mono text-[11px] px-2 py-0.5 rounded bg-[var(--bg-input)] text-[var(--text-secondary)]">
              app: {snapshot.active_foreground_app}
            </span>
          )}
        </div>

        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => setShowKeyUp((v) => !v)}
            className={`rounded-md border px-2 py-1 text-[11px] font-medium cursor-pointer transition ${
              showKeyUp
                ? "border-[var(--accent)]/40 bg-[var(--accent-soft)] text-[var(--accent)]"
                : "border-[var(--border-hairline)] bg-[var(--bg-input)] text-[var(--text-secondary)]"
            }`}
          >
            {zh ? "显示松开事件 ↑" : "Show Key-Up ↑"}
          </button>
          <button
            type="button"
            onClick={onTogglePrivacyMask}
            className={`inline-flex items-center gap-1 rounded-md border px-2.5 py-1 text-[11.5px] font-medium cursor-pointer transition ${
              privacyMask
                ? "border-[var(--accent)]/40 bg-[var(--accent-soft)] text-[var(--accent)]"
                : "border-[var(--border-hairline)] bg-[var(--bg-input)] text-[var(--text-secondary)]"
            }`}
          >
            {privacyMask ? <EyeOff className="w-3.5 h-3.5" /> : <Eye className="w-3.5 h-3.5" />}
            {t.activity.privacyMask}
          </button>
        </div>
      </div>

      <div className="flex-1 min-h-[320px] grid grid-cols-1 lg:grid-cols-2 gap-4">
        <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] p-4 flex flex-col gap-3">
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-2 text-[13px] font-semibold text-[var(--text-primary)]">
              <MousePointer2 className="w-4 h-4 text-[var(--accent)]" />
              {t.activity.livePointerTitle}
            </div>
            <div className="flex items-center gap-1.5">
              {(["Left", "Middle", "Right"] as const).map((btn) => {
                const active = Boolean(pressedButtons[btn]);
                const label = zh
                  ? btn === "Left"
                    ? "左键"
                    : btn === "Right"
                    ? "右键"
                    : "中键"
                  : btn[0];
                return (
                  <span
                    key={btn}
                    className={`px-2 py-0.5 rounded text-[10.5px] font-medium transition ${
                      active
                        ? "bg-[var(--accent)] text-white"
                        : "bg-[var(--bg-input)] text-[var(--text-secondary)]"
                    }`}
                  >
                    {label}
                  </span>
                );
              })}
            </div>
          </div>

          <div className="relative flex-1 min-h-[195px] rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] overflow-hidden">
            <svg viewBox="-110 -70 220 140" className="w-full h-full">
              <line x1="-110" y1="0" x2="110" y2="0" stroke="var(--border-hairline)" strokeWidth="0.7" />
              <line x1="0" y1="-70" x2="0" y2="70" stroke="var(--border-hairline)" strokeWidth="0.7" />
              <circle cx="0" cy="0" r="34" fill="none" stroke="var(--border-hairline)" strokeDasharray="3 3" strokeWidth="0.7" />
              {trail.length > 1 && (
                <polyline
                  fill="none"
                  stroke="var(--accent)"
                  strokeWidth="2.2"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  opacity="0.78"
                  points={trail.map((p) => `${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(" ")}
                />
              )}
              {trail.length > 0 && (
                <circle cx={trail[trail.length - 1].x} cy={trail[trail.length - 1].y} r="5" fill="var(--accent)" />
              )}
            </svg>

            <div className="absolute top-2.5 left-3 font-mono text-[10.5px] text-[var(--text-tertiary)]">
              Δ({velocity.dx >= 0 ? `+${velocity.dx}` : velocity.dx},{" "}
              {velocity.dy >= 0 ? `+${velocity.dy}` : velocity.dy})
              {velocity.events > 0 ? ` · ×${velocity.events}` : ""}
            </div>

            {scrollImpulse && (
              <div className="absolute bottom-2.5 left-3 right-3 flex items-center justify-between text-[11px] font-mono text-[var(--text-primary)] bg-[var(--bg-card)]/90 border border-[var(--border-hairline)] rounded-lg px-2.5 py-1">
                <span>
                  {scrollImpulse.source === "trackpad"
                    ? zh
                      ? "触控板滚动"
                      : "Trackpad"
                    : zh
                    ? "鼠标滚轮"
                    : "Wheel"}{" "}
                  {scrollImpulse.dy < 0 ? "↑" : scrollImpulse.dy > 0 ? "↓" : ""}{" "}
                  {scrollImpulse.dx < 0 ? "←" : scrollImpulse.dx > 0 ? "→" : ""} Δ(
                  {Math.round(scrollImpulse.dx)}, {Math.round(scrollImpulse.dy)})
                </span>
                <span className="text-[var(--accent)] font-semibold">×{scrollImpulse.count}</span>
              </div>
            )}
          </div>

          <div className="grid grid-cols-1 sm:grid-cols-2 gap-3 pt-1">
            <div className="space-y-1">
              <div className="text-[11px] font-medium text-[var(--text-tertiary)]">
                {zh ? "当前按住的键" : "Currently Held Keys"}
              </div>
              <div className="flex flex-wrap gap-1 min-h-[24px]">
                {activeHeldList.length === 0 ? (
                  <span className="text-[11.5px] text-[var(--text-tertiary)]">—</span>
                ) : (
                  activeHeldList.map((k) => (
                    <Kbd key={k} active>
                      {k}
                    </Kbd>
                  ))
                )}
              </div>
            </div>
            <div className="space-y-1">
              <div className="text-[11px] font-medium text-[var(--text-tertiary)]">
                {zh ? "最近触控板手势" : "Recent Gestures"}
              </div>
              <div className="flex flex-wrap gap-1 min-h-[24px]">
                {recentGestures.length === 0 ? (
                  <span className="text-[11.5px] text-[var(--text-tertiary)]">—</span>
                ) : (
                  recentGestures.map((g) => (
                    <span
                      key={g.seq}
                      className="rounded bg-[var(--bg-input)] border border-[var(--border-hairline)] px-1.5 py-0.5 text-[10.5px] font-mono text-[var(--text-primary)]"
                    >
                      {g.detail}
                    </span>
                  ))
                )}
              </div>
            </div>
          </div>
        </div>

        <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] p-4 flex flex-col gap-3 min-h-0">
          <div>
            <div className="flex items-center gap-2 text-[13px] font-semibold text-[var(--text-primary)]">
              <Keyboard className="w-4 h-4 text-[var(--accent)]" />
              {t.activity.liveKeysTitle}
            </div>
            <p className="text-[11.5px] text-[var(--text-secondary)] mt-0.5">
              {t.activity.liveKeysHint}
            </p>
          </div>

          <div className="flex-1 overflow-y-auto space-y-1.5 pr-1">
            {recentKeys.length === 0 ? (
              <div className="py-12 text-center text-[12px] text-[var(--text-tertiary)]">
                {t.activity.noActivityYet}
              </div>
            ) : (
              recentKeys.map((k) => {
                const srcOs =
                  k.direction === "incoming"
                    ? k.peer_host_id
                      ? peerOsMap[k.peer_host_id]
                      : undefined
                    : snapshot.os;
                const dstOs =
                  k.direction === "outgoing"
                    ? k.peer_host_id
                      ? peerOsMap[k.peer_host_id]
                      : undefined
                    : snapshot.os;
                const redact = privacyMask && isPlainTypingKey(k.raw_key) && !k.rule_name;
                const raw = redact ? "•" : displayKeyLabel(k.raw_key ?? "", srcOs);
                const mappedList = (k.mapped_keys ?? []).map((m) =>
                  privacyMask && isPlainTypingKey(m) && !k.rule_name
                    ? "•"
                    : displayKeyLabel(m, dstOs)
                );
                const transformed =
                  Boolean(k.rule_name) ||
                  (mappedList.length > 0 && (mappedList.length > 1 || mappedList[0] !== raw));
                const routeLabel =
                  k.direction === "outgoing"
                    ? `${localLabel} → ${hostNameOf(k.peer_host_id)}`
                    : k.direction === "incoming"
                    ? `${hostNameOf(k.peer_host_id)} → ${localLabel}`
                    : localLabel;

                return (
                  <div
                    key={k.seq}
                    className="rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card-subtle)] px-3 py-2 flex items-center justify-between gap-2 text-[11.5px]"
                  >
                    <div className="flex items-center gap-1.5 min-w-0 flex-wrap">
                      <span className="text-[10px] font-mono text-[var(--text-tertiary)]">
                        {k.state === "down" ? "↓" : "↑"}
                      </span>
                      <Kbd>{raw}</Kbd>
                      <ArrowRight className="w-3 h-3 text-[var(--text-tertiary)] shrink-0" />
                      <div className="flex items-center gap-1 flex-wrap">
                        {mappedList.length === 0 ? (
                          <span className="text-[11px] text-[var(--text-tertiary)]">
                            {zh ? "已吞并" : "swallowed"}
                          </span>
                        ) : (
                          mappedList.map((m, idx) => (
                            <Kbd key={idx} active={transformed}>
                              {m}
                            </Kbd>
                          ))
                        )}
                      </div>
                      {k.count > 1 && (
                        <span className="text-[10px] font-mono font-semibold px-1.5 py-0.2 rounded-full bg-[var(--accent-soft)] text-[var(--accent)]">
                          ×{k.count}
                        </span>
                      )}
                    </div>

                    <div className="flex items-center gap-1.5 shrink-0">
                      {k.rule_name && (
                        <span className="text-[10px] font-medium px-1.5 py-0.5 rounded bg-[var(--accent-soft)] text-[var(--accent)] max-w-[130px] truncate">
                          {k.rule_name}
                        </span>
                      )}
                      <span className="text-[10px] font-mono text-[var(--text-tertiary)] max-w-[130px] truncate">
                        {routeLabel}
                      </span>
                    </div>
                  </div>
                );
              })
            )}
          </div>
        </div>
      </div>
    </div>
  );
};
