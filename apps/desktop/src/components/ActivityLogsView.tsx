import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowDown,
  ArrowUp,
  Check,
  ChevronDown,
  ChevronRight,
  Copy,
  Eye,
  EyeOff,
  Pause,
  Play,
  Search,
  Table2,
  Trash2,
} from "lucide-react";
import { COPY, type Locale } from "../i18n";
import type { DaemonStatusSnapshot, InputActivitySummary, LogEntrySummary, OsKind } from "../types";
import { buildHostNameMap } from "../utils/format";
import { displayKeyLabel, isPlainTypingKey } from "../utils/keys";
import { AppleSegmented } from "./AppleControls";
import { InputVisualizer } from "./InputVisualizer";

interface ActivityLogsViewProps {
  locale: Locale;
  snapshot: DaemonStatusSnapshot;
  inTauri: boolean;
  onFetchLogs: (sinceSeq?: number) => Promise<LogEntrySummary[] | null>;
  onClearLogs: () => Promise<boolean>;
  onFetchInputActivity: (
    sinceSeq: number,
    enableCapture: boolean
  ) => Promise<InputActivitySummary[]>;
}

type LogTypeKind = "system" | "input" | "inject";
type ChannelKind =
  | "keyboard"
  | "mouse"
  | "trackpad"
  | "clipboard"
  | "file"
  | "crossing"
  | "network"
  | "system";

interface StructuredRow {
  key: string;
  timestamp_ms: number;
  last_timestamp_ms?: number | null;
  level: string;
  type: LogTypeKind;
  channel: ChannelKind;
  sourceId: string;
  sourceName: string;
  targetId: string;
  targetName: string;
  count: number;
  summary: string;
  kvFields: Array<[string, string]>;
  rawLine: string;
  rawJson: string;
}

function formatTime(ms: number): string {
  const d = new Date(ms);
  const pad = (n: number, len = 2) => String(n).padStart(len, "0");
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}.${pad(
    d.getMilliseconds(),
    3
  )}`;
}

function buildLogKv(entry: LogEntrySummary): Array<[string, string]> {
  const kv: Array<[string, string]> = [
    ["seq", String(entry.seq)],
    ["target", entry.target],
    ["level", entry.level.toUpperCase()],
  ];
  if (entry.peer_id) kv.push(["peer_id", entry.peer_id]);
  if ((entry.repeat_count ?? 1) > 1) kv.push(["repeat_count", String(entry.repeat_count)]);
  const parenMatch = entry.message.match(/^(.*?)\s*\(([^()]+)\)$/);
  if (parenMatch) {
    for (const tok of parenMatch[2].match(/([a-zA-Z0-9_.-]+)=("[^"]*"|\S+)/g) ?? []) {
      const idx = tok.indexOf("=");
      if (idx > 0) kv.push([tok.slice(0, idx), tok.slice(idx + 1)]);
    }
  }
  kv.push(["message", entry.message]);
  return kv;
}

function inferChannelFromLog(entry: LogEntrySummary): ChannelKind {
  switch ((entry.category || "").toLowerCase()) {
    case "clipboard":
      return "clipboard";
    case "file":
      return "file";
    case "crossing":
      return "crossing";
    case "network":
      return "network";
    case "input":
      return "keyboard";
    default:
      return "system";
  }
}

function channelFromActivity(item: InputActivitySummary): ChannelKind {
  switch (item.kind) {
    case "key":
      return "keyboard";
    case "mouse_move":
    case "mouse_button":
      return "mouse";
    case "scroll":
      return item.source === "trackpad" ? "trackpad" : "mouse";
    case "gesture":
      return "trackpad";
    case "crossing":
      return "crossing";
    default:
      return "system";
  }
}

function describeActivity(
  item: InputActivitySummary,
  zh: boolean,
  privacyMask: boolean,
  sourceOs?: OsKind,
  targetOs?: OsKind
): string {
  if (item.kind === "mouse_move") {
    const dx = Math.round(item.dx);
    const dy = Math.round(item.dy);
    return zh
      ? `指针移动 (${dx >= 0 ? `+${dx}` : dx}, ${dy >= 0 ? `+${dy}` : dy})`
      : `Move (${dx >= 0 ? `+${dx}` : dx}, ${dy >= 0 ? `+${dy}` : dy})`;
  }
  if (item.kind === "scroll") {
    const src =
      item.source === "trackpad"
        ? zh
          ? "触控板"
          : "Trackpad"
        : zh
        ? "滚轮"
        : "Wheel";
    return zh
      ? `${src}滚动 (${Math.round(item.dx)}, ${Math.round(item.dy)})`
      : `${src} scroll (${Math.round(item.dx)}, ${Math.round(item.dy)})`;
  }
  if (item.kind === "mouse_button") {
    const btnMap: Record<string, string> = zh
      ? { Left: "左键", Right: "右键", Middle: "中键" }
      : { Left: "Left", Right: "Right", Middle: "Middle" };
    const btn = btnMap[item.raw_key ?? ""] ?? item.raw_key ?? "";
    const st = item.state === "down" ? (zh ? "按下" : "down") : zh ? "松开" : "up";
    return `${btn} ${st}`;
  }
  if (item.kind === "key") {
    const redact = privacyMask && isPlainTypingKey(item.raw_key) && !item.rule_name;
    const raw = redact ? "•" : displayKeyLabel(item.raw_key ?? "", sourceOs);
    const mapped = (item.mapped_keys ?? [])
      .map((k) =>
        privacyMask && isPlainTypingKey(k) && !item.rule_name ? "•" : displayKeyLabel(k, targetOs)
      )
      .join(" + ");
    const st = item.state === "down" ? "↓" : "↑";
    const rule = item.rule_name ? ` · ${item.rule_name}` : "";
    return `${raw} ${st}${mapped && mapped !== raw ? ` → ${mapped}` : ""}${rule}`;
  }
  if (item.kind === "gesture") return item.detail ?? (zh ? "触控板手势" : "Trackpad gesture");
  return item.detail ?? (zh ? "边缘穿越" : "Edge crossing");
}

function buildActivityKv(
  item: InputActivitySummary,
  privacyMask: boolean
): Array<[string, string]> {
  const maskKey = (k: string) => (privacyMask && isPlainTypingKey(k) ? "•" : k);
  const kv: Array<[string, string]> = [
    ["seq", String(item.seq)],
    ["kind", item.kind],
    ["direction", item.direction],
    ["count", String(item.count)],
  ];
  if (item.peer_host_id) kv.push(["peer_host_id", item.peer_host_id]);
  if (item.source) kv.push(["source", item.source]);
  if (item.dx !== 0 || item.dy !== 0) {
    kv.push(["dx", item.dx.toFixed(1)], ["dy", item.dy.toFixed(1)]);
  }
  if (item.raw_key) kv.push(["raw_key", maskKey(item.raw_key)]);
  if (item.mapped_keys && item.mapped_keys.length > 0) {
    kv.push(["mapped_keys", item.mapped_keys.map(maskKey).join(", ")]);
  }
  if (item.state) kv.push(["state", item.state]);
  if (item.rule_name) kv.push(["rule", item.rule_name]);
  if (item.foreground_app) kv.push(["foreground_app", item.foreground_app]);
  if (item.detail) kv.push(["detail", item.detail]);
  return kv;
}

export const ActivityLogsView: React.FC<ActivityLogsViewProps> = ({
  locale,
  snapshot,
  inTauri,
  onFetchLogs,
  onClearLogs,
  onFetchInputActivity,
}) => {
  const t = COPY[locale];
  const zh = locale === "zh";

  const [tab, setTab] = useState<"system" | "input" | "visualizer">("system");
  const [paused, setPaused] = useState(false);
  const [privacyMask, setPrivacyMask] = useState(false);
  const [copiedLogs, setCopiedLogs] = useState(false);
  const [expandedKey, setExpandedKey] = useState<string | null>(null);
  const [clearToken, setClearToken] = useState(0);

  const [sortAsc, setSortAsc] = useState(true);
  const [levelFilter, setLevelFilter] = useState("ALL");
  const [channelFilter, setChannelFilter] = useState("all");
  const [search, setSearch] = useState("");

  const [logs, setLogs] = useState<LogEntrySummary[]>([]);
  const [activity, setActivity] = useState<InputActivitySummary[]>([]);
  const [inputTrimmed, setInputTrimmed] = useState(false);
  const activitySeqRef = useRef(0);
  const clearGenRef = useRef(0);
  const scrollContainerRef = useRef<HTMLDivElement | null>(null);
  const autoScrollLockedRef = useRef(true);

  const localId = snapshot.host_id || "local";
  const localLabel = snapshot.host_name || (zh ? "本机" : "Local");
  const hostNames = useMemo(() => buildHostNameMap(snapshot, localLabel), [snapshot, localLabel]);
  const hostOsMap = useMemo(() => {
    const map: Record<string, OsKind> = { [localId]: snapshot.os };
    for (const k of snapshot.known_peers ?? []) map[k.host_id] = k.os;
    for (const p of snapshot.peers) map[p.host_id] = p.os;
    return map;
  }, [localId, snapshot.os, snapshot.known_peers, snapshot.peers]);
  const hostNameOf = (id?: string | null) => {
    if (!id || id === localId) return localLabel;
    return hostNames[id] ?? id;
  };

  useEffect(() => {
    setChannelFilter("all");
    setExpandedKey(null);
  }, [tab]);

  useEffect(() => {
    if (paused || tab !== "system") return;
    let cancelled = false;
    let inFlight = false;
    const load = async () => {
      if (cancelled || inFlight) return;
      inFlight = true;
      const gen = clearGenRef.current;
      try {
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
              message:
                "Peer 'Windows Workstation' connected via IP (en0) (direction=Bidirectional)",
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
          ]);
          return;
        }
        const entries = await onFetchLogs(0);
        if (!cancelled && gen === clearGenRef.current && entries !== null) {
          setLogs(entries);
        }
      } finally {
        inFlight = false;
      }
    };
    void load();
    const id = window.setInterval(load, 1100);
    return () => {
      cancelled = true;
      window.clearInterval(id);
    };
  }, [inTauri, onFetchLogs, paused, tab]);

  useEffect(() => {
    if (paused || tab !== "input") return;
    let cancelled = false;
    if (!inTauri) {
      const now = Date.now();
      setActivity([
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
      ]);
      return;
    }
    let inFlight = false;
    const poll = async () => {
      if (cancelled || inFlight) return;
      inFlight = true;
      const gen = clearGenRef.current;
      try {
        const firstPoll = activitySeqRef.current === 0;
        const batch = await onFetchInputActivity(activitySeqRef.current, true);
        if (cancelled || gen !== clearGenRef.current || batch.length === 0) return;
        if (firstPoll && batch[0].seq > 1 && batch.length >= 120) {
          setInputTrimmed(true);
        }
        activitySeqRef.current = Math.max(activitySeqRef.current, batch[batch.length - 1].seq);
        setActivity((prev) => {
          const bySeq = new Map<number, InputActivitySummary>();
          for (const p of prev) bySeq.set(p.seq, p);
          for (const b of batch) bySeq.set(b.seq, b);
          const merged = [...bySeq.values()].sort((a, b) => a.seq - b.seq);
          if (merged.length > 320) {
            setInputTrimmed(true);
            return merged.slice(-320);
          }
          return merged;
        });
      } finally {
        inFlight = false;
      }
    };
    void poll();
    const id = window.setInterval(poll, 800);
    return () => {
      cancelled = true;
      window.clearInterval(id);
    };
  }, [inTauri, onFetchInputActivity, paused, tab]);

  const allRows = useMemo<StructuredRow[]>(() => {
    const rows: StructuredRow[] = [];

    if (tab === "system") {
      for (const e of logs) {
        const peerId = e.peer_id ?? "";
        const count = e.repeat_count ?? 1;
        const rawLine = `${formatTime(e.last_timestamp_ms ?? e.timestamp_ms)} ${e.level
          .toUpperCase()
          .padEnd(5)} [${e.target}]${peerId ? ` peer=${peerId}` : ""} ${e.message}${
          count > 1 ? ` (×${count})` : ""
        }`;
        rows.push({
          key: `log-${e.seq}`,
          timestamp_ms: e.timestamp_ms,
          last_timestamp_ms: e.last_timestamp_ms,
          level: e.level.toUpperCase(),
          type: "system",
          channel: inferChannelFromLog(e),
          sourceId: localId,
          sourceName: localLabel,
          targetId: peerId || localId,
          targetName: peerId ? hostNameOf(peerId) : localLabel,
          count,
          summary: e.message,
          kvFields: buildLogKv(e),
          rawLine,
          rawJson: JSON.stringify(e),
        });
      }
    }

    if (tab === "input") {
      for (const a of activity) {
        const type: LogTypeKind = a.direction === "incoming" ? "inject" : "input";
        const sourceId = a.direction === "incoming" ? a.peer_host_id || "remote" : localId;
        const targetId = a.direction === "outgoing" ? a.peer_host_id || "remote" : localId;
        const sourceName = hostNameOf(sourceId);
        const targetName = hostNameOf(targetId);
        const maskKey = (k: string) => (privacyMask && isPlainTypingKey(k) ? "•" : k);
        const maskedRawKey = a.raw_key ? maskKey(a.raw_key) : undefined;
        const safeObj = privacyMask
          ? {
              ...a,
              raw_key: maskedRawKey,
              mapped_keys: a.mapped_keys?.map(maskKey),
            }
          : a;
        const rawLine = `${formatTime(a.last_timestamp_ms ?? a.timestamp_ms)} INFO  [${type}::${
          a.kind
        }] ${sourceName} -> ${targetName} ${
          maskedRawKey
            ? `key=${maskedRawKey}(${a.state ?? ""})`
            : `dx=${a.dx.toFixed(1)} dy=${a.dy.toFixed(1)}`
        }${a.rule_name ? ` rule="${a.rule_name}"` : ""}${a.count > 1 ? ` (×${a.count})` : ""}`;
        rows.push({
          key: `act-${a.seq}`,
          timestamp_ms: a.timestamp_ms,
          last_timestamp_ms: a.last_timestamp_ms,
          level: "INFO",
          type,
          channel: channelFromActivity(a),
          sourceId,
          sourceName,
          targetId,
          targetName,
          count: a.count,
          summary: describeActivity(a, zh, privacyMask, hostOsMap[sourceId], hostOsMap[targetId]),
          kvFields: buildActivityKv(a, privacyMask),
          rawLine,
          rawJson: JSON.stringify(safeObj),
        });
      }
    }

    rows.sort((a, b) => {
      const ta = a.last_timestamp_ms ?? a.timestamp_ms;
      const tb = b.last_timestamp_ms ?? b.timestamp_ms;
      return sortAsc ? ta - tb : tb - ta;
    });
    return rows;
  }, [tab, logs, activity, zh, privacyMask, sortAsc, hostNames, hostOsMap, localId, localLabel]);

  const filteredRows = useMemo(() => {
    const q = search.trim().toLowerCase();
    return allRows.filter((row) => {
      if (tab === "system" && levelFilter !== "ALL" && row.level !== levelFilter) return false;
      if (channelFilter !== "all" && row.channel !== channelFilter) return false;
      if (q) {
        const hay = `${row.summary} ${row.rawLine} ${row.sourceName} ${row.targetName}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }, [allRows, tab, levelFilter, channelFilter, search]);

  useEffect(() => {
    if (tab === "visualizer" || !sortAsc || !autoScrollLockedRef.current) return;
    const el = scrollContainerRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [filteredRows.length, sortAsc, tab]);

  const handleScrollContainer = () => {
    const el = scrollContainerRef.current;
    if (!el || !sortAsc) return;
    autoScrollLockedRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 36;
  };

  const handleClear = async () => {
    clearGenRef.current += 1;
    if (inTauri) {
      const ok = await onClearLogs();
      if (!ok) return;
    }
    clearGenRef.current += 1;
    setLogs([]);
    setActivity([]);
    setInputTrimmed(false);
    setExpandedKey(null);
    activitySeqRef.current = 0;
    setClearToken((c) => c + 1);
  };

  const handleCopyRaw = async () => {
    const text = filteredRows.map((r) => r.rawLine).join("\n");
    try {
      await navigator.clipboard.writeText(text || "(empty)");
      setCopiedLogs(true);
      window.setTimeout(() => setCopiedLogs(false), 1800);
    } catch {
      // ignore
    }
  };

  const typeLabel = (k: LogTypeKind) => {
    if (!zh) return k === "system" ? "System" : k === "input" ? "Input" : "Inject";
    return k === "system" ? "系统" : k === "input" ? "输入" : "注入";
  };

  const levelLabel = (lvl: string) => {
    if (!zh) return lvl;
    if (lvl === "ERROR") return "错误";
    if (lvl === "WARN") return "警告";
    return "信息";
  };

  const channelLabels: Record<ChannelKind, string> = zh
    ? {
        keyboard: "键盘",
        mouse: "鼠标",
        trackpad: "触控板",
        clipboard: "剪贴板",
        file: "文件",
        crossing: "跨屏",
        network: "网络",
        system: "系统",
      }
    : {
        keyboard: "Keyboard",
        mouse: "Mouse",
        trackpad: "Trackpad",
        clipboard: "Clipboard",
        file: "File",
        crossing: "Crossing",
        network: "Network",
        system: "System",
      };

  const moduleOptions: ChannelKind[] =
    tab === "system"
      ? ["network", "crossing", "clipboard", "file", "system"]
      : ["keyboard", "mouse", "trackpad", "crossing"];

  const filterSelectClass =
    "rounded-md border border-[var(--border-hairline)] bg-[var(--bg-input)] px-2 py-1 text-[11.5px] text-[var(--text-primary)] focus:outline-none focus:border-[var(--accent)] cursor-pointer";

  return (
    <div className="max-w-[1040px] mx-auto flex flex-col min-h-[460px] gap-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <AppleSegmented<"system" | "input" | "visualizer">
          size="sm"
          value={tab}
          onChange={setTab}
          options={[
            { value: "system", label: zh ? "系统日志" : "System Logs" },
            { value: "input", label: zh ? "输入监控" : "Input Monitor" },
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

      {tab !== "visualizer" ? (
        <div className="flex-1 min-h-0 flex flex-col gap-2.5">
          <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] p-2.5 space-y-2">
            <div className="flex flex-wrap items-center gap-2">
              {tab === "input" && (
                <button
                  type="button"
                  onClick={() => setPrivacyMask((v) => !v)}
                  className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] px-2 py-1 text-[11.5px] text-[var(--text-secondary)] cursor-pointer"
                >
                  {privacyMask ? <EyeOff className="w-3 h-3" /> : <Eye className="w-3 h-3" />}
                  {privacyMask ? (zh ? "已遮蔽字符" : "Masked") : zh ? "显示按键名" : "Plain Keys"}
                </button>
              )}

              <div className="relative flex-1 min-w-[160px]">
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
                  onClick={handleCopyRaw}
                  title={zh ? "复制原始日志" : "Copy raw logs"}
                  className="inline-flex items-center gap-1 px-2 py-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[11.5px] text-[var(--text-secondary)] cursor-pointer"
                >
                  {copiedLogs ? (
                    <Check className="w-3.5 h-3.5 text-emerald-500" />
                  ) : (
                    <Copy className="w-3.5 h-3.5" />
                  )}
                  {zh ? "复制原始" : "Copy Raw"}
                </button>
              </div>
            </div>

            <div className="flex flex-wrap items-center gap-1.5 pt-1 border-t border-[var(--border-hairline)]">
              {tab === "system" && (
                <select
                  aria-label="Level"
                  value={levelFilter}
                  onChange={(e) => setLevelFilter(e.target.value)}
                  className={filterSelectClass}
                >
                  <option value="ALL">{zh ? "全部级别" : "All Levels"}</option>
                  <option value="INFO">{zh ? "信息" : "Info"}</option>
                  <option value="WARN">{zh ? "警告" : "Warn"}</option>
                  <option value="ERROR">{zh ? "错误" : "Error"}</option>
                </select>
              )}

              <select
                aria-label="Module"
                value={channelFilter}
                onChange={(e) => setChannelFilter(e.target.value)}
                className={filterSelectClass}
              >
                <option value="all">{zh ? "全部模块" : "All Modules"}</option>
                {moduleOptions.map((ch) => (
                  <option key={ch} value={ch}>
                    {channelLabels[ch]}
                  </option>
                ))}
              </select>

              <button
                type="button"
                onClick={() => setSortAsc((v) => !v)}
                className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-input)] px-2 py-1 text-[11.5px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] cursor-pointer ml-auto"
              >
                {sortAsc ? <ArrowDown className="w-3 h-3" /> : <ArrowUp className="w-3 h-3" />}
                {sortAsc ? (zh ? "时间正序" : "Oldest First") : zh ? "最新在上" : "Newest First"}
              </button>
            </div>
          </div>

          <div className="flex-1 min-h-[300px] rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] overflow-hidden flex flex-col">
            <div
              ref={scrollContainerRef}
              onScroll={handleScrollContainer}
              className="flex-1 overflow-auto"
            >
              <table className="w-full text-left border-collapse text-[11.5px]">
                <thead className="sticky top-0 z-10 bg-[var(--bg-card-subtle)] border-b border-[var(--border-hairline)] text-[11px] font-semibold text-[var(--text-secondary)]">
                  <tr>
                    <th className="px-3 py-2 whitespace-nowrap">{zh ? "时间" : "Time"}</th>
                    <th className="px-2 py-2 whitespace-nowrap">
                      {tab === "system" ? (zh ? "级别" : "Level") : zh ? "类型" : "Type"}
                    </th>
                    <th className="px-2 py-2 whitespace-nowrap">{zh ? "模块" : "Module"}</th>
                    <th className="px-2 py-2 whitespace-nowrap">{zh ? "来源 → 目标" : "Route"}</th>
                    <th className="px-3 py-2 w-full">
                      {zh ? "事件摘要（点击展开详情）" : "Summary (click for details)"}
                    </th>
                  </tr>
                </thead>

                <tbody className="divide-y divide-[var(--border-hairline)]">
                  {filteredRows.length === 0 ? (
                    <tr>
                      <td
                        colSpan={5}
                        className="py-12 text-center text-[var(--text-tertiary)] text-[12.5px]"
                      >
                        {t.activity.emptyLogs}
                      </td>
                    </tr>
                  ) : (
                    <>
                      {tab === "input" && inputTrimmed && sortAsc && (
                        <tr className="bg-[var(--bg-card-subtle)]/70">
                          <td colSpan={5} className="px-3 py-1.5 text-center">
                            <div className="flex items-center gap-2 text-[10.5px] text-[var(--text-tertiary)]">
                              <span className="flex-1 border-t border-dashed border-[var(--border-strong)]" />
                              <span className="shrink-0">
                                {zh
                                  ? "更早的输入记录已超出缓冲上限（320 条）被自动清理"
                                  : "Earlier input records exceeded the 320-entry buffer and were trimmed"}
                              </span>
                              <span className="flex-1 border-t border-dashed border-[var(--border-strong)]" />
                            </div>
                          </td>
                        </tr>
                      )}
                      {filteredRows.map((row) => {
                        const expanded = expandedKey === row.key;
                        const lvlClass =
                          row.level === "ERROR"
                            ? "text-[var(--red)] bg-[var(--red-soft)]"
                            : row.level === "WARN"
                            ? "text-[var(--amber)] bg-[var(--amber-soft)]"
                            : "text-[var(--text-secondary)] bg-[var(--bg-input)]";
                        const typeClass =
                          row.type === "inject"
                            ? "text-emerald-700 dark:text-emerald-300 bg-emerald-500/12"
                            : row.type === "input"
                            ? "text-blue-700 dark:text-blue-300 bg-blue-500/12"
                            : "text-[var(--text-secondary)] bg-[var(--bg-input)]";
                        return (
                          <React.Fragment key={row.key}>
                            <tr
                              onClick={() =>
                                setExpandedKey((cur) => (cur === row.key ? null : row.key))
                              }
                              className="hover:bg-[var(--bg-card-subtle)] transition cursor-pointer"
                            >
                              <td className="px-3 py-1.5 font-mono text-[10.5px] text-[var(--text-tertiary)] whitespace-nowrap">
                                {formatTime(row.last_timestamp_ms ?? row.timestamp_ms)}
                              </td>
                              <td className="px-2 py-1.5 whitespace-nowrap">
                                {tab === "system" ? (
                                  <span
                                    className={`text-[10.5px] font-medium px-1.5 py-0.5 rounded ${lvlClass}`}
                                  >
                                    {levelLabel(row.level)}
                                  </span>
                                ) : (
                                  <span
                                    className={`text-[10.5px] font-medium px-1.5 py-0.5 rounded ${typeClass}`}
                                  >
                                    {typeLabel(row.type)}
                                  </span>
                                )}
                              </td>
                              <td className="px-2 py-1.5 whitespace-nowrap text-[11px] text-[var(--text-secondary)]">
                                {channelLabels[row.channel]}
                              </td>
                              <td className="px-2 py-1.5 whitespace-nowrap text-[var(--text-primary)]">
                                {row.sourceId === row.targetId ? (
                                  <span>{row.sourceName}</span>
                                ) : (
                                  <span className="inline-flex items-center gap-1">
                                    <span>{row.sourceName}</span>
                                    <span className="text-[var(--text-tertiary)]">→</span>
                                    <span>{row.targetName}</span>
                                  </span>
                                )}
                              </td>
                              <td className="px-3 py-1.5 text-[var(--text-primary)]">
                                <div className="flex items-center justify-between gap-2">
                                  <span className="inline-flex items-center gap-1.5 min-w-0">
                                    {expanded ? (
                                      <ChevronDown className="w-3 h-3 text-[var(--text-tertiary)] shrink-0" />
                                    ) : (
                                      <ChevronRight className="w-3 h-3 text-[var(--text-tertiary)] shrink-0" />
                                    )}
                                    <span className="truncate">{row.summary}</span>
                                  </span>
                                  {row.count > 1 && (
                                    <span className="font-mono text-[10.5px] font-semibold px-1.5 py-0.2 rounded-full bg-[var(--accent-soft)] text-[var(--accent)] shrink-0">
                                      ×{row.count}
                                    </span>
                                  )}
                                </div>
                              </td>
                            </tr>

                            {expanded && (
                              <tr className="bg-[var(--bg-card-subtle)]">
                                <td colSpan={5} className="px-4 py-2.5">
                                  <div className="rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] p-3 space-y-2">
                                    <div className="flex items-center justify-between gap-2 text-[11px]">
                                      <span className="font-semibold text-[var(--text-secondary)]">
                                        {zh ? "结构化字段 (Key-Value)" : "Structured Fields (Key-Value)"}
                                      </span>
                                      <button
                                        type="button"
                                        onClick={(e) => {
                                          e.stopPropagation();
                                          void navigator.clipboard.writeText(row.rawJson).catch(() => {});
                                        }}
                                        className="inline-flex items-center gap-1 rounded border border-[var(--border-hairline)] px-2 py-0.5 text-[10.5px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] cursor-pointer"
                                      >
                                        <Copy className="w-3 h-3" />
                                        {zh ? "复制原始 JSON" : "Copy Raw JSON"}
                                      </button>
                                    </div>
                                    <div className="grid grid-cols-1 sm:grid-cols-2 gap-x-4 gap-y-1 font-mono text-[11px]">
                                      {row.kvFields.map(([k, v], i) => (
                                        <div key={`${k}-${i}`} className="flex gap-2 min-w-0">
                                          <span className="text-[var(--text-tertiary)] shrink-0">
                                            {k}=
                                          </span>
                                          <span className="text-[var(--text-primary)] break-all">
                                            {v}
                                          </span>
                                        </div>
                                      ))}
                                    </div>
                                  </div>
                                </td>
                              </tr>
                            )}
                          </React.Fragment>
                        );
                      })}
                      {tab === "input" && inputTrimmed && !sortAsc && (
                        <tr className="bg-[var(--bg-card-subtle)]/70">
                          <td colSpan={5} className="px-3 py-1.5 text-center">
                            <div className="flex items-center gap-2 text-[10.5px] text-[var(--text-tertiary)]">
                              <span className="flex-1 border-t border-dashed border-[var(--border-strong)]" />
                              <span className="shrink-0">
                                {zh
                                  ? "更早的输入记录已超出缓冲上限（320 条）被自动清理"
                                  : "Earlier input records exceeded the 320-entry buffer and were trimmed"}
                              </span>
                              <span className="flex-1 border-t border-dashed border-[var(--border-strong)]" />
                            </div>
                          </td>
                        </tr>
                      )}
                    </>
                  )}
                </tbody>
              </table>
            </div>

            <div className="px-3.5 py-1.5 border-t border-[var(--border-hairline)] bg-[var(--bg-card-subtle)] flex items-center justify-between text-[11px] text-[var(--text-tertiary)]">
              <span className="inline-flex items-center gap-1.5">
                <Table2 className="w-3.5 h-3.5" />
                {tab === "system"
                  ? zh
                    ? `共 ${filteredRows.length} 条系统日志 · 仅存内存（最多保留 3000 条）`
                    : `${filteredRows.length} system logs · in-memory ring (up to 3,000)`
                  : zh
                  ? `共 ${filteredRows.length} 条输入记录 · 移动/滚动/手势自动聚合（最多保留 320 条）`
                  : `${filteredRows.length} input records · motion/scroll/gestures coalesced (last 320)`}
              </span>
              <span>
                {sortAsc
                  ? zh
                    ? "顺序：从上到下（贴底自动滚）"
                    : "Order: Top → Bottom"
                  : zh
                  ? "顺序：最新在上"
                  : "Order: Newest First"}
              </span>
            </div>
          </div>
        </div>
      ) : (
        <InputVisualizer
          locale={locale}
          snapshot={snapshot}
          inTauri={inTauri}
          paused={paused}
          privacyMask={privacyMask}
          onTogglePrivacyMask={() => setPrivacyMask((v) => !v)}
          localLabel={localLabel}
          hostNameOf={hostNameOf}
          onFetchInputActivity={onFetchInputActivity}
          clearToken={clearToken}
        />
      )}
    </div>
  );
};
