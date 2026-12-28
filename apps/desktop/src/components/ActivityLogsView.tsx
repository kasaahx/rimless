import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  ArrowRight,
  Copy,
  Download,
  Eye,
  EyeOff,
  Keyboard,
  MousePointer2,
  Pause,
  Play,
  Search,
  Terminal,
  Trash2,
} from "lucide-react";
import { COPY, type Locale } from "../i18n";
import type { DaemonStatusSnapshot, InputActivitySummary, LogEntrySummary } from "../types";
import { AppleSegmented, Kbd, PageHeader } from "./AppleControls";

interface ActivityLogsViewProps {
  locale: Locale;
  snapshot: DaemonStatusSnapshot;
  inTauri: boolean;
  onFetchLogs: (sinceSeq?: number) => Promise<LogEntrySummary[]>;
  onClearLogs: () => Promise<void>;
  onFetchInputActivity: (sinceSeq: number, enableCapture: boolean) => Promise<InputActivitySummary[]>;
  onExportDiagnostics: () => Promise<void>;
}

interface UnifiedLogRow {
  key: string;
  timestamp_ms: number;
  last_timestamp_ms?: number | null;
  level: string;
  category: string;
  target: string;
  peer_id?: string | null;
  repeat_count: number;
  message: string;
  isInputActivity?: boolean;
}

function formatTime(ms: number): string {
  const d = new Date(ms);
  const pad = (n: number, len = 2) => String(n).padStart(len, "0");
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}.${pad(
    d.getMilliseconds(),
    3
  )}`;
}

function isPlainTypingKey(code: string | null | undefined): boolean {
  if (!code) return false;
  return /^(Key[A-Z]|Digit[0-9])$/.test(code);
}

function shortKeyLabel(code: string): string {
  return code
    .replace(/^Key/, "")
    .replace(/^Digit/, "")
    .replace(/^ControlLeft$/, "L-Ctrl")
    .replace(/^ControlRight$/, "R-Ctrl")
    .replace(/^AltLeft$/, "L-Alt/Opt")
    .replace(/^AltRight$/, "R-Alt/Opt")
    .replace(/^SuperLeft$/, "L-Cmd/Win")
    .replace(/^SuperRight$/, "R-Cmd/Win")
    .replace(/^ShiftLeft$/, "L-Shift")
    .replace(/^ShiftRight$/, "R-Shift");
}

function describeActivity(
  item: InputActivitySummary,
  zh: boolean,
  privacyMask: boolean,
  hostNameOf: (id?: string | null) => string
): string {
  const dirLabel =
    item.direction === "outgoing"
      ? `→ ${hostNameOf(item.peer_host_id)}`
      : item.direction === "incoming"
      ? `← ${hostNameOf(item.peer_host_id)}`
      : zh
      ? "本机"
      : "Local";

  if (item.kind === "mouse_move") {
    const dx = Math.round(item.dx);
    const dy = Math.round(item.dy);
    return `${zh ? "鼠标移动" : "Mouse move"} ${dirLabel} · Δ(${dx >= 0 ? `+${dx}` : dx}, ${
      dy >= 0 ? `+${dy}` : dy
    })`;
  }
  if (item.kind === "scroll") {
    const src =
      item.source === "trackpad"
        ? zh
          ? "触控板滚动"
          : "Trackpad scroll"
        : zh
        ? "滚轮滚动"
        : "Wheel scroll";
    return `${src} ${dirLabel} · Δ(${Math.round(item.dx)}, ${Math.round(item.dy)})`;
  }
  if (item.kind === "mouse_button") {
    return `${zh ? "鼠标按键" : "Mouse"} ${item.raw_key ?? ""} ${item.state ?? ""} ${dirLabel}`;
  }
  if (item.kind === "key") {
    const raw =
      privacyMask && isPlainTypingKey(item.raw_key) && !item.rule_name
        ? "•"
        : shortKeyLabel(item.raw_key ?? "");
    const mapped = (item.mapped_keys ?? [])
      .map((k) => (privacyMask && isPlainTypingKey(k) && !item.rule_name ? "•" : shortKeyLabel(k)))
      .join(" + ");
    const ruleTag = item.rule_name ? ` [${item.rule_name}]` : "";
    return `${zh ? "按键" : "Key"} ${raw} ${item.state === "down" ? "↓" : "↑"}${
      mapped && mapped !== raw ? ` → ${mapped}` : ""
    }${ruleTag} ${dirLabel}`;
  }
  if (item.kind === "gesture") {
    return `${zh ? "手势" : "Gesture"} ${item.detail ?? ""} ${dirLabel}`;
  }
  return `${zh ? "切屏" : "Crossing"} ${item.detail ?? dirLabel}`;
}

export const ActivityLogsView: React.FC<ActivityLogsViewProps> = ({
  locale,
  snapshot,
  inTauri,
  onFetchLogs,
  onClearLogs,
  onFetchInputActivity,
  onExportDiagnostics,
}) => {
  const t = COPY[locale];
  const zh = locale === "zh";

  const [tab, setTab] = useState<"logs" | "visualizer">("logs");
  const [paused, setPaused] = useState(false);
  const [includeInputInLogs, setIncludeInputInLogs] = useState(true);
  const [privacyMask, setPrivacyMask] = useState(true);

  const [levelFilter, setLevelFilter] = useState<"ALL" | "INFO" | "WARN" | "ERROR">("ALL");
  const [categoryFilter, setCategoryFilter] = useState<string>("all");
  const [peerFilter, setPeerFilter] = useState<string>("all");
  const [timeWindowMs, setTimeWindowMs] = useState<number>(0); // 0 = all
  const [search, setSearch] = useState("");

  const [logs, setLogs] = useState<LogEntrySummary[]>([]);
  const [activity, setActivity] = useState<InputActivitySummary[]>([]);
  const activitySeqRef = useRef<number>(0);

  // Trail state for the live pointer radar
  const [trail, setTrail] = useState<Array<{ x: number; y: number }>>([{ x: 0, y: 0 }]);
  const [pressedButtons, setPressedButtons] = useState<Record<string, boolean>>({});
  const [lastScroll, setLastScroll] = useState<{ dx: number; dy: number; count: number; ts: number } | null>(null);
  const cursorPosRef = useRef<{ x: number; y: number }>({ x: 0, y: 0 });

  const hostNames = useMemo(() => {
    const map: Record<string, string> = { [snapshot.host_id]: snapshot.host_name };
    for (const p of snapshot.peers) map[p.host_id] = p.host_name;
    for (const k of snapshot.known_peers ?? []) {
      if (!map[k.host_id]) map[k.host_id] = k.host_name;
    }
    return map;
  }, [snapshot]);

  const hostNameOf = (id?: string | null) => (id ? hostNames[id] ?? id : snapshot.host_name);

  // Poll system logs when Logs tab is active
  useEffect(() => {
    if (paused || tab !== "logs") return;
    let cancelled = false;
    const load = async () => {
      if (!inTauri) {
        const now = Date.now();
        setLogs([
          {
            seq: 1,
            timestamp_ms: now - 48_000,
            level: "INFO",
            target: "rimless::mesh",
            category: "network",
            peer_id: "desktop-00000002",
            repeat_count: 1,
            message: "Peer 'Windows Workstation' connected via IP (en0) (direction=Bidirectional)",
          },
          {
            seq: 2,
            timestamp_ms: now - 22_000,
            level: "INFO",
            target: "rimless::crossing",
            category: "crossing",
            peer_id: "desktop-00000002",
            repeat_count: 1,
            message: "Crossed Top edge -> desktop-00000002 (win-0)",
          },
          {
            seq: 3,
            timestamp_ms: now - 8_000,
            level: "INFO",
            target: "rimless::clipboard",
            category: "clipboard",
            peer_id: "desktop-00000002",
            repeat_count: 2,
            last_timestamp_ms: now - 6_500,
            message: "Synchronized text clipboard (412 B)",
          },
        ]);
        return;
      }
      const entries = await onFetchLogs(0);
      if (!cancelled) setLogs(entries);
    };
    load();
    const id = window.setInterval(load, 1200);
    return () => {
      cancelled = true;
      window.clearInterval(id);
    };
  }, [inTauri, onFetchLogs, paused, tab]);

  // Poll opt-in input activity stream ONLY while Visualizer tab is open OR "includeInputInLogs" is toggled on
  const shouldStreamActivity = !paused && (tab === "visualizer" || includeInputInLogs);

  useEffect(() => {
    if (!shouldStreamActivity) return;
    let cancelled = false;

    const mergeBatch = (batch: InputActivitySummary[]) => {
      if (batch.length === 0) return;
      const newestSeq = batch[batch.length - 1].seq;
      activitySeqRef.current = Math.max(activitySeqRef.current, newestSeq);

      // Update live pointer radar & button state from incoming batch
      for (const item of batch) {
        if (item.kind === "mouse_move") {
          const nx = Math.max(-92, Math.min(92, cursorPosRef.current.x + item.dx * 0.28));
          const ny = Math.max(-56, Math.min(56, cursorPosRef.current.y + item.dy * 0.28));
          cursorPosRef.current = { x: nx, y: ny };
          setTrail((prev) => [...prev.slice(-26), { x: nx, y: ny }]);
        } else if (item.kind === "mouse_button" && item.raw_key) {
          const btn = item.raw_key;
          setPressedButtons((prev) => ({ ...prev, [btn]: item.state === "down" }));
        } else if (item.kind === "scroll") {
          setLastScroll({ dx: item.dx, dy: item.dy, count: item.count, ts: item.timestamp_ms });
        }
      }

      setActivity((prev) => {
        const bySeq = new Map<number, InputActivitySummary>();
        for (const p of prev) bySeq.set(p.seq, p);
        for (const b of batch) bySeq.set(b.seq, b);
        const merged = [...bySeq.values()].sort((a, b) => a.seq - b.seq);
        return merged.slice(-260);
      });
    };

    if (!inTauri) {
      // Interactive browser preview simulation so preview mode demonstrates coalesced telemetry!
      const now = Date.now();
      mergeBatch([
        {
          seq: 101,
          timestamp_ms: now - 4200,
          last_timestamp_ms: now - 3980,
          kind: "mouse_move",
          direction: "outgoing",
          peer_host_id: "desktop-00000002",
          count: 48,
          dx: 164,
          dy: -28,
        },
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
        {
          seq: 103,
          timestamp_ms: now - 1600,
          last_timestamp_ms: now - 1420,
          kind: "scroll",
          direction: "outgoing",
          peer_host_id: "desktop-00000002",
          count: 14,
          dx: 0,
          dy: -180,
          source: "trackpad",
        },
        {
          seq: 104,
          timestamp_ms: now - 700,
          kind: "gesture",
          direction: "outgoing",
          peer_host_id: "desktop-00000002",
          count: 1,
          dx: 0,
          dy: 0,
          source: "trackpad",
          detail: "Swipe Left",
        },
      ]);
      return;
    }

    const poll = async () => {
      const batch = await onFetchInputActivity(activitySeqRef.current, true);
      if (!cancelled) mergeBatch(batch);
    };
    poll();
    const intervalMs = tab === "visualizer" ? 160 : 900;
    const id = window.setInterval(poll, intervalMs);
    return () => {
      cancelled = true;
      window.clearInterval(id);
    };
  }, [inTauri, onFetchInputActivity, shouldStreamActivity, tab]);

  // Gently recenter pointer radar dot after inactivity
  useEffect(() => {
    if (tab !== "visualizer") return;
    const id = window.setInterval(() => {
      cursorPosRef.current = {
        x: cursorPosRef.current.x * 0.85,
        y: cursorPosRef.current.y * 0.85,
      };
    }, 500);
    return () => window.clearInterval(id);
  }, [tab]);

  const unifiedRows = useMemo<UnifiedLogRow[]>(() => {
    const rows: UnifiedLogRow[] = logs.map((e) => ({
      key: `log-${e.seq}`,
      timestamp_ms: e.timestamp_ms,
      last_timestamp_ms: e.last_timestamp_ms,
      level: e.level.toUpperCase(),
      category: e.category || "system",
      target: e.target,
      peer_id: e.peer_id,
      repeat_count: e.repeat_count ?? 1,
      message: e.message,
    }));

    if (includeInputInLogs) {
      for (const a of activity) {
        rows.push({
          key: `act-${a.seq}`,
          timestamp_ms: a.timestamp_ms,
          last_timestamp_ms: a.last_timestamp_ms,
          level: "INFO",
          category: a.kind === "crossing" ? "crossing" : "input",
          target: `input::${a.kind}`,
          peer_id: a.peer_host_id,
          repeat_count: a.count,
          message: describeActivity(a, zh, privacyMask, hostNameOf),
          isInputActivity: true,
        });
      }
    }

    rows.sort((a, b) => b.timestamp_ms - a.timestamp_ms);
    return rows;
  }, [logs, activity, includeInputInLogs, zh, privacyMask, hostNames]);

  const filteredRows = useMemo(() => {
    const cutoff = timeWindowMs > 0 ? Date.now() - timeWindowMs : 0;
    const q = search.trim().toLowerCase();
    return unifiedRows.filter((row) => {
      if (levelFilter !== "ALL" && row.level !== levelFilter) return false;
      if (categoryFilter !== "all" && row.category !== categoryFilter) return false;
      if (peerFilter !== "all" && row.peer_id !== peerFilter) return false;
      if (cutoff > 0 && (row.last_timestamp_ms ?? row.timestamp_ms) < cutoff) return false;
      if (q) {
        const hay = `${row.target} ${row.message} ${row.peer_id ?? ""}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }, [unifiedRows, levelFilter, categoryFilter, peerFilter, timeWindowMs, search]);

  const recentKeys = useMemo(
    () => activity.filter((a) => a.kind === "key").slice(-24).reverse(),
    [activity]
  );

  const recentGestures = useMemo(
    () => activity.filter((a) => a.kind === "gesture").slice(-6).reverse(),
    [activity]
  );

  const handleClear = async () => {
    setLogs([]);
    setActivity([]);
    setTrail([{ x: 0, y: 0 }]);
    activitySeqRef.current = 0;
    if (inTauri) await onClearLogs();
  };

  const handleCopy = async () => {
    const text = filteredRows
      .map(
        (r) =>
          `[${formatTime(r.timestamp_ms)}] [${r.level}] [${r.category}] ${r.message}${
            r.repeat_count > 1 ? ` (×${r.repeat_count})` : ""
          }`
      )
      .join("\n");
    try {
      await navigator.clipboard.writeText(text || "(empty)");
    } catch {
      // ignore
    }
  };

  const categoryLabels: Record<string, string> = zh
    ? {
        all: "全部类型",
        network: "网络",
        crossing: "切屏",
        input: "输入",
        clipboard: "剪贴板",
        file: "文件",
        system: "系统",
      }
    : {
        all: "All Categories",
        network: "Network",
        crossing: "Crossing",
        input: "Input",
        clipboard: "Clipboard",
        file: "Files",
        system: "System",
      };

  const activeTargetLabel = snapshot.active_target_host_id
    ? hostNameOf(snapshot.active_target_host_id)
    : `${snapshot.host_name} (${zh ? "本机" : "Local"})`;

  return (
    <div className="max-w-[940px] mx-auto flex flex-col h-full gap-4">
      <PageHeader
        title={t.activity.title}
        subtitle={t.activity.subtitle}
        right={
          <div className="flex items-center gap-2">
            <AppleSegmented<"logs" | "visualizer">
              size="sm"
              value={tab}
              onChange={setTab}
              options={[
                { value: "logs", label: t.activity.tabLogs },
                { value: "visualizer", label: t.activity.tabVisualizer },
              ]}
            />
            <button
              type="button"
              onClick={() => setPaused((p) => !p)}
              className="inline-flex items-center gap-1 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] px-2.5 py-1 text-[12px] font-medium text-[var(--text-primary)] transition cursor-pointer"
            >
              {paused ? <Play className="w-3.5 h-3.5" /> : <Pause className="w-3.5 h-3.5" />}
              {paused ? t.activity.resume : t.activity.pause}
            </button>
          </div>
        }
      />

      {tab === "logs" && (
        <div className="flex-1 min-h-0 flex flex-col gap-3">
          {/* Filter Bar */}
          <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] p-3 flex flex-wrap items-center gap-2">
            <AppleSegmented<"ALL" | "INFO" | "WARN" | "ERROR">
              size="sm"
              value={levelFilter}
              onChange={setLevelFilter}
              options={[
                { value: "ALL", label: "ALL" },
                { value: "INFO", label: "INFO" },
                { value: "WARN", label: "WARN" },
                { value: "ERROR", label: "ERROR" },
              ]}
            />

            <select
              aria-label="Category"
              value={categoryFilter}
              onChange={(e) => setCategoryFilter(e.target.value)}
              className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-input)] px-2 py-1 text-[11.5px] text-[var(--text-primary)] cursor-pointer focus:outline-none"
            >
              {Object.entries(categoryLabels).map(([val, label]) => (
                <option key={val} value={val}>
                  {label}
                </option>
              ))}
            </select>

            <select
              aria-label="Time Window"
              value={timeWindowMs}
              onChange={(e) => setTimeWindowMs(Number(e.target.value))}
              className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-input)] px-2 py-1 text-[11.5px] text-[var(--text-primary)] cursor-pointer focus:outline-none"
            >
              <option value={0}>{zh ? "全部时间" : "All time"}</option>
              <option value={60_000}>{zh ? "最近 1 分钟" : "Last 1m"}</option>
              <option value={300_000}>{zh ? "最近 5 分钟" : "Last 5m"}</option>
              <option value={1_800_000}>{zh ? "最近 30 分钟" : "Last 30m"}</option>
            </select>

            {snapshot.peers.length > 0 && (
              <select
                aria-label="Device Filter"
                value={peerFilter}
                onChange={(e) => setPeerFilter(e.target.value)}
                className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-input)] px-2 py-1 text-[11.5px] text-[var(--text-primary)] cursor-pointer focus:outline-none"
              >
                <option value="all">{zh ? "全部设备" : "All devices"}</option>
                {snapshot.peers.map((p) => (
                  <option key={p.host_id} value={p.host_id}>
                    {p.host_name}
                  </option>
                ))}
              </select>
            )}

            <button
              type="button"
              onClick={() => setIncludeInputInLogs((v) => !v)}
              className={`inline-flex items-center gap-1 rounded-md border px-2 py-1 text-[11.5px] font-medium transition cursor-pointer ${
                includeInputInLogs
                  ? "border-[var(--accent)] bg-[var(--accent-soft)] text-[var(--accent)]"
                  : "border-[var(--border-hairline)] bg-[var(--bg-card)] text-[var(--text-secondary)]"
              }`}
            >
              <Activity className="w-3 h-3" />
              {t.activity.includeInput}
            </button>

            <div className="relative flex-1 min-w-[150px]">
              <Search className="w-3.5 h-3.5 text-[var(--text-tertiary)] absolute left-2.5 top-1/2 -translate-y-1/2" />
              <input
                type="text"
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                placeholder={t.activity.searchPlaceholder}
                className="w-full rounded-md bg-[var(--bg-input)] border border-[var(--border-hairline)] focus:border-[var(--accent)] pl-8 pr-2.5 py-1 text-[11.5px] text-[var(--text-primary)] placeholder:text-[var(--text-tertiary)] focus:outline-none"
              />
            </div>

            <div className="flex items-center gap-1">
              <button
                type="button"
                onClick={handleClear}
                title={t.activity.clear}
                className="p-1.5 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-secondary)] cursor-pointer"
              >
                <Trash2 className="w-3.5 h-3.5" />
              </button>
              <button
                type="button"
                onClick={handleCopy}
                title={t.activity.copy}
                className="p-1.5 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-secondary)] cursor-pointer"
              >
                <Copy className="w-3.5 h-3.5" />
              </button>
              <button
                type="button"
                onClick={onExportDiagnostics}
                className="inline-flex items-center gap-1 rounded-md bg-[var(--bg-input)] hover:opacity-85 text-[var(--text-primary)] text-[11.5px] font-medium px-2.5 py-1 cursor-pointer"
              >
                <Download className="w-3 h-3" />
                {t.activity.exportDiag}
              </button>
            </div>
          </div>

          {/* Coalesced Log Console */}
          <div className="flex-1 min-h-[280px] rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] overflow-hidden flex flex-col">
            <div className="px-3.5 py-2 border-b border-[var(--border-hairline)] bg-[var(--bg-card-subtle)] flex items-center justify-between text-[11px] text-[var(--text-tertiary)]">
              <span className="inline-flex items-center gap-1.5">
                <Terminal className="w-3.5 h-3.5" />
                {zh ? `共 ${filteredRows.length} 条记录（高频移动已按 250ms 自动聚合）` : `${filteredRows.length} entries (motion coalesced in 250ms buckets)`}
              </span>
              <button
                type="button"
                onClick={() => setPrivacyMask((v) => !v)}
                className="inline-flex items-center gap-1 text-[var(--text-secondary)] hover:text-[var(--text-primary)] cursor-pointer"
              >
                {privacyMask ? <EyeOff className="w-3 h-3" /> : <Eye className="w-3 h-3" />}
                {privacyMask ? (zh ? "已遮蔽字符键" : "Typing masked") : zh ? "显示全部字符" : "Showing all keys"}
              </button>
            </div>

            <div className="flex-1 overflow-y-auto divide-y divide-[var(--border-hairline)] font-mono text-[11.5px]">
              {filteredRows.length === 0 ? (
                <div className="py-12 text-center text-[var(--text-tertiary)] font-sans text-[12.5px]">
                  {t.activity.emptyLogs}
                </div>
              ) : (
                filteredRows.map((row) => {
                  const lvlTone =
                    row.level === "ERROR"
                      ? "text-[var(--red)] bg-[var(--red-soft)]"
                      : row.level === "WARN"
                      ? "text-[var(--amber)] bg-[var(--amber-soft)]"
                      : row.isInputActivity
                      ? "text-[var(--green)] bg-[var(--green-soft)]"
                      : "text-[var(--accent)] bg-[var(--accent-soft)]";
                  return (
                    <div
                      key={row.key}
                      className="px-3.5 py-1.5 flex items-baseline gap-2.5 hover:bg-[var(--bg-card-subtle)] transition"
                    >
                      <span className="text-[10.5px] text-[var(--text-tertiary)] shrink-0">
                        {formatTime(row.last_timestamp_ms ?? row.timestamp_ms)}
                      </span>
                      <span
                        className={`text-[10px] font-semibold px-1.5 py-0.2 rounded shrink-0 ${lvlTone}`}
                      >
                        {row.isInputActivity ? "INPUT" : row.level}
                      </span>
                      <span className="text-[10.5px] text-[var(--text-tertiary)] shrink-0 w-16 truncate">
                        {row.category}
                      </span>
                      <span className="text-[var(--text-primary)] flex-1 break-all">
                        {row.message}
                      </span>
                      {row.repeat_count > 1 && (
                        <span className="text-[10.5px] font-semibold px-1.5 py-0.2 rounded-full bg-[var(--bg-input)] text-[var(--text-primary)] shrink-0">
                          ×{row.repeat_count}
                        </span>
                      )}
                    </div>
                  );
                })
              )}
            </div>
          </div>
        </div>
      )}

      {tab === "visualizer" && (
        <div className="flex-1 min-h-0 flex flex-col gap-3">
          {/* Top Telemetry Controls & Privacy */}
          <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] px-4 py-2.5 flex flex-wrap items-center justify-between gap-2 text-[12px]">
            <div className="flex items-center gap-2.5">
              <span className="inline-flex items-center gap-1.5 font-medium text-[var(--text-primary)]">
                <span className="w-2 h-2 rounded-full bg-[var(--green)] animate-pulse" />
                {zh ? "当前焦点：" : "Active target:"}
                <span className="text-[var(--accent)]">{activeTargetLabel}</span>
              </span>
              {snapshot.active_foreground_app && (
                <span className="font-mono text-[11px] px-2 py-0.5 rounded bg-[var(--bg-input)] text-[var(--text-secondary)]">
                  app: {snapshot.active_foreground_app}
                </span>
              )}
            </div>

            <button
              type="button"
              onClick={() => setPrivacyMask((v) => !v)}
              className={`inline-flex items-center gap-1.5 rounded-md border px-2.5 py-1 text-[11.5px] font-medium cursor-pointer transition ${
                privacyMask
                  ? "border-[var(--accent)]/40 bg-[var(--accent-soft)] text-[var(--accent)]"
                  : "border-[var(--border-hairline)] bg-[var(--bg-input)] text-[var(--text-secondary)]"
              }`}
            >
              {privacyMask ? <EyeOff className="w-3.5 h-3.5" /> : <Eye className="w-3.5 h-3.5" />}
              {t.activity.privacyMask}
            </button>
          </div>

          {/* Two-Column Visualizer Grid */}
          <div className="flex-1 min-h-[320px] grid grid-cols-1 lg:grid-cols-2 gap-4">
            {/* Left: Pointer & Trackpad Micro-Radar */}
            <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] p-4 flex flex-col gap-3">
              <div className="flex items-center justify-between">
                <div className="flex items-center gap-2 text-[13px] font-semibold text-[var(--text-primary)]">
                  <MousePointer2 className="w-4 h-4 text-[var(--accent)]" />
                  {t.activity.livePointerTitle}
                </div>
                <div className="flex items-center gap-1.5">
                  {(["Left", "Middle", "Right"] as const).map((btn) => (
                    <span
                      key={btn}
                      className={`px-2 py-0.5 rounded text-[10.5px] font-mono font-medium transition ${
                        pressedButtons[btn]
                          ? "bg-[var(--accent)] text-white"
                          : "bg-[var(--bg-input)] text-[var(--text-tertiary)]"
                      }`}
                    >
                      {btn[0]}
                    </span>
                  ))}
                </div>
              </div>

              <div className="relative flex-1 min-h-[190px] rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] overflow-hidden">
                <svg viewBox="-110 -70 220 140" className="w-full h-full">
                  <line x1="-110" y1="0" x2="110" y2="0" stroke="var(--border-hairline)" strokeWidth="0.7" />
                  <line x1="0" y1="-70" x2="0" y2="70" stroke="var(--border-hairline)" strokeWidth="0.7" />
                  <circle cx="0" cy="0" r="34" fill="none" stroke="var(--border-hairline)" strokeDasharray="3 3" strokeWidth="0.7" />
                  {trail.length > 1 && (
                    <polyline
                      fill="none"
                      stroke="var(--accent)"
                      strokeWidth="2"
                      strokeLinecap="round"
                      strokeLinejoin="round"
                      opacity="0.75"
                      points={trail.map((p) => `${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(" ")}
                    />
                  )}
                  {trail.length > 0 && (
                    <circle
                      cx={trail[trail.length - 1].x}
                      cy={trail[trail.length - 1].y}
                      r="4.5"
                      fill="var(--accent)"
                    />
                  )}
                </svg>

                {lastScroll && (
                  <div className="absolute bottom-2.5 left-3 right-3 flex items-center justify-between text-[11px] font-mono text-[var(--text-secondary)]">
                    <span>
                      {zh ? "最近滚动" : "Last scroll"} Δ({Math.round(lastScroll.dx)},{" "}
                      {Math.round(lastScroll.dy)})
                    </span>
                    <span className="px-1.5 py-0.2 rounded bg-[var(--bg-card)] border border-[var(--border-hairline)]">
                      ×{lastScroll.count}
                    </span>
                  </div>
                )}
              </div>

              {/* Recent Gestures Strip */}
              <div className="space-y-1.5">
                <div className="text-[11px] font-medium text-[var(--text-tertiary)]">
                  {zh ? "最近触控板手势" : "Recent Trackpad Gestures"}
                </div>
                <div className="flex flex-wrap gap-1.5 min-h-[26px]">
                  {recentGestures.length === 0 ? (
                    <span className="text-[11.5px] text-[var(--text-tertiary)]">
                      {zh ? "暂无手势触发" : "No gestures yet"}
                    </span>
                  ) : (
                    recentGestures.map((g) => (
                      <span
                        key={g.seq}
                        className="inline-flex items-center gap-1 rounded-md bg-[var(--bg-input)] border border-[var(--border-hairline)] px-2 py-0.5 text-[11px] font-mono text-[var(--text-primary)]"
                      >
                        {g.detail}
                      </span>
                    ))
                  )}
                </div>
              </div>
            </div>

            {/* Right: Keystroke Translation Pipeline */}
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
                    const redact = privacyMask && isPlainTypingKey(k.raw_key) && !k.rule_name;
                    const raw = redact ? "•" : shortKeyLabel(k.raw_key ?? "");
                    const mappedList = (k.mapped_keys ?? []).map((m) =>
                      privacyMask && isPlainTypingKey(m) && !k.rule_name ? "•" : shortKeyLabel(m)
                    );
                    const transformed =
                      Boolean(k.rule_name) ||
                      (mappedList.length > 0 && (mappedList.length > 1 || mappedList[0] !== raw));
                    return (
                      <div
                        key={k.seq}
                        className="rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card-subtle)] px-3 py-2 flex items-center justify-between gap-2 text-[11.5px]"
                      >
                        <div className="flex items-center gap-2 min-w-0 flex-wrap">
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
                        </div>

                        <div className="flex items-center gap-1.5 shrink-0">
                          {k.rule_name && (
                            <span className="text-[10px] font-medium px-1.5 py-0.5 rounded bg-[var(--accent-soft)] text-[var(--accent)] max-w-[140px] truncate">
                              {k.rule_name}
                            </span>
                          )}
                          <span className="text-[10px] font-mono text-[var(--text-tertiary)]">
                            {k.direction === "local"
                              ? zh
                                ? "本机"
                                : "local"
                              : hostNameOf(k.peer_host_id)}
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
      )}
    </div>
  );
};
