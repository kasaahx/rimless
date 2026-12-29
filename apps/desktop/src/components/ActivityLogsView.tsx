import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  ArrowDown,
  ArrowRight,
  ArrowUp,
  ChevronDown,
  ChevronRight,
  Code2,
  Copy,
  Download,
  Eye,
  EyeOff,
  Keyboard,
  MousePointer2,
  Pause,
  Play,
  Search,
  Table2,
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
  onFetchInputActivity: (
    sinceSeq: number,
    enableCapture: boolean
  ) => Promise<InputActivitySummary[]>;
  onExportDiagnostics: () => Promise<void>;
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
  hasHiddenDetail: boolean;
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

function formatDirectionI18n(rawDir: string, zh: boolean): string {
  const lower = rawDir.toLowerCase();
  if (lower.includes("outgoing")) return zh ? "仅本机控制它" : "Outgoing Only";
  if (lower.includes("incoming")) return zh ? "仅它控制本机" : "Incoming Only";
  return zh ? "双向互控" : "Bidirectional";
}

function formatEdgeI18n(edge: string, zh: boolean): string {
  if (!zh) return edge;
  switch (edge.toLowerCase()) {
    case "left":
      return "左";
    case "right":
      return "右";
    case "top":
      return "上";
    case "bottom":
      return "下";
    default:
      return edge;
  }
}

/**
 * Extracts `key=value` pairs emitted by `tracing` (e.g. `foo=bar (a=1 b=2)`), returning
 * clean localized main summary + structured KV fields (raw details stay tucked in expandable drawer!).
 */
function parseDaemonLogStructured(
  entry: LogEntrySummary,
  channel: ChannelKind,
  zh: boolean,
  hostNameOf: (id?: string | null) => string
): { summary: string; hasHiddenDetail: boolean; kvFields: Array<[string, string]> } {
  const message = entry.message;
  const kv: Array<[string, string]> = [
    ["seq", String(entry.seq)],
    ["target", entry.target],
    ["level", entry.level.toUpperCase()],
  ];
  if (entry.peer_id) kv.push(["peer_id", entry.peer_id]);
  if ((entry.repeat_count ?? 1) > 1) kv.push(["repeat_count", String(entry.repeat_count)]);

  // Parse trailing tracing `(k=v k2=v2)` fields if present
  const parenMatch = message.match(/^(.*?)\s*\(([^()]+)\)$/);
  if (parenMatch) {
    const fieldTokens = parenMatch[2].match(/([a-zA-Z0-9_.-]+)=("[^"]*"|\S+)/g) ?? [];
    for (const tok of fieldTokens) {
      const idx = tok.indexOf("=");
      if (idx > 0) kv.push([tok.slice(0, idx), tok.slice(idx + 1)]);
    }
  }
  kv.push(["raw_message", message]);

  let m: RegExpMatchArray | null;

  m = message.match(
    /^Peer '([^']+)' connected via ([^(]+?)(?:\s*\(([^)]+)\))?\s*\(direction=([^)]+)\)$/
  );
  if (m) {
    const [, name, transport, iface, dir] = m;
    const link = iface ? `${transport.trim()} (${iface})` : transport.trim();
    return {
      summary: zh
        ? `设备「${name}」已连接 · ${link} · ${formatDirectionI18n(dir, true)}`
        : `Connected '${name}' via ${link} (${formatDirectionI18n(dir, false)})`,
      hasHiddenDetail: true,
      kvFields: kv,
    };
  }

  m = message.match(/^Crossed (\w+) edge -> ([^\s]+)\s*\(([^)]+)\)$/);
  if (m) {
    const [, edge, targetId, displayId] = m;
    return {
      summary: zh
        ? `从${formatEdgeI18n(edge, true)}边缘穿越至「${hostNameOf(targetId)}」`
        : `Crossed ${edge} edge to ${hostNameOf(targetId)} (${displayId})`,
      hasHiddenDetail: true,
      kvFields: kv,
    };
  }

  m = message.match(/^Updated control direction for ([^\s]+) -> (\w+)$/);
  if (m) {
    return {
      summary: zh
        ? `更新「${hostNameOf(m[1])}」控制方向为「${formatDirectionI18n(m[2], true)}」`
        : `Control direction for ${hostNameOf(m[1])} set to ${formatDirectionI18n(m[2], false)}`,
      hasHiddenDetail: true,
      kvFields: kv,
    };
  }

  m = message.match(/^Saved custom input profile for ([^\s]+)$/);
  if (m) {
    return {
      summary: zh
        ? `已保存「${hostNameOf(m[1])}」的专属键鼠配置`
        : `Saved custom input profile for ${hostNameOf(m[1])}`,
      hasHiddenDetail: true,
      kvFields: kv,
    };
  }

  m = message.match(/^Reset ([^\s]+) to inherit global input defaults$/);
  if (m) {
    return {
      summary: zh
        ? `已将「${hostNameOf(m[1])}」恢复为全局默认配置`
        : `Reset ${hostNameOf(m[1])} to global defaults`,
      hasHiddenDetail: true,
      kvFields: kv,
    };
  }

  m = message.match(/^Offering '([^']+)' \((\d+) B\) to ([^\s]+)$/);
  if (m) {
    const bytes = Number(m[2]);
    const sizeText =
      bytes >= 1024 * 1024
        ? `${(bytes / (1024 * 1024)).toFixed(1)} MB`
        : `${Math.max(1, Math.round(bytes / 1024))} KB`;
    return {
      summary: zh
        ? `向「${hostNameOf(m[3])}」发送文件「${m[1]}」(${sizeText})`
        : `Sending '${m[1]}' (${sizeText}) to ${hostNameOf(m[3])}`,
      hasHiddenDetail: true,
      kvFields: kv,
    };
  }

  m = message.match(/^Paused peer '([^']+)' \(trust preserved\)$/);
  if (m) {
    return {
      summary: zh
        ? `已暂停设备「${hostNameOf(m[1])}」（保留信任关系）`
        : `Paused peer '${hostNameOf(m[1])}' (trust preserved)`,
      hasHiddenDetail: true,
      kvFields: kv,
    };
  }

  m = message.match(/^Resumed peer '([^']+)'$/);
  if (m) {
    return {
      summary: zh
        ? `已恢复设备「${hostNameOf(m[1])}」连接`
        : `Resumed peer '${hostNameOf(m[1])}'`,
      hasHiddenDetail: true,
      kvFields: kv,
    };
  }

  if (message.includes("local clipboard change detected")) {
    return {
      summary: zh ? "检测到本机剪贴板变化" : "Local clipboard change detected",
      hasHiddenDetail: true,
      kvFields: kv,
    };
  }
  if (message.includes("sending local clipboard text")) {
    return {
      summary: zh ? "发送本机文本剪贴板" : "Sending local clipboard text",
      hasHiddenDetail: true,
      kvFields: kv,
    };
  }
  if (message.includes("applied clipboard text")) {
    return {
      summary: zh ? "已同步远端文本剪贴板" : "Applied remote clipboard text",
      hasHiddenDetail: true,
      kvFields: kv,
    };
  }
  if (message.includes("applied clipboard HTML")) {
    return {
      summary: zh ? "已同步远端富文本剪贴板" : "Applied remote HTML clipboard",
      hasHiddenDetail: true,
      kvFields: kv,
    };
  }
  if (message.includes("Synchronized text clipboard")) {
    return {
      summary: zh ? "已同步文本剪贴板" : "Synchronized text clipboard",
      hasHiddenDetail: true,
      kvFields: kv,
    };
  }
  if (message.startsWith("Rimless daemon started")) {
    return {
      summary: zh ? "Rimless 后台服务已启动" : "Rimless daemon started",
      hasHiddenDetail: true,
      kvFields: kv,
    };
  }

  // Fallback for any custom/low-level tracing record: clean localized category summary in main list,
  // full raw English trace + KV fields hidden inside expandable detail drawer (zero mixed language!)
  const fallbackMap: Record<ChannelKind, { zh: string; en: string }> = {
    clipboard: { zh: "剪贴板同步日志（点击展开详情）", en: "Clipboard event (click for details)" },
    file: { zh: "文件传输日志（点击展开详情）", en: "File transfer event (click for details)" },
    crossing: { zh: "跨屏路由日志（点击展开详情）", en: "Crossing event (click for details)" },
    network: { zh: "网络连接日志（点击展开详情）", en: "Network link event (click for details)" },
    keyboard: { zh: "键盘引擎日志（点击展开详情）", en: "Keyboard engine event (click for details)" },
    mouse: { zh: "鼠标驱动日志（点击展开详情）", en: "Mouse driver event (click for details)" },
    trackpad: { zh: "触控板驱动日志（点击展开详情）", en: "Trackpad driver event (click for details)" },
    system: { zh: "系统运行日志（点击展开详情）", en: "System daemon log (click for details)" },
  };
  return {
    summary: zh ? fallbackMap[channel].zh : message,
    hasHiddenDetail: true,
    kvFields: kv,
  };
}

function inferChannelFromLog(entry: LogEntrySummary): ChannelKind {
  const cat = (entry.category || "").toLowerCase();
  if (cat === "clipboard") return "clipboard";
  if (cat === "file") return "file";
  if (cat === "crossing") return "crossing";
  if (cat === "network") return "network";
  if (cat === "input") return "keyboard";
  return "system";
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

function describeActivityI18n(
  item: InputActivitySummary,
  zh: boolean,
  privacyMask: boolean
): string {
  if (item.kind === "mouse_move") {
    const dx = Math.round(item.dx);
    const dy = Math.round(item.dy);
    return zh
      ? `指针移动 (${dx >= 0 ? `+${dx}` : dx}, ${dy >= 0 ? `+${dy}` : dy})`
      : `Move (${dx >= 0 ? `+${dx}` : dx}, ${dy >= 0 ? `+${dy}` : dy})`;
  }
  if (item.kind === "scroll") {
    const dx = Math.round(item.dx);
    const dy = Math.round(item.dy);
    const src =
      item.source === "trackpad"
        ? zh
          ? "触控板"
          : "Trackpad"
        : zh
        ? "滚轮"
        : "Wheel";
    return zh ? `${src}滚动 (${dx}, ${dy})` : `${src} scroll (${dx}, ${dy})`;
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
    const raw = redact ? "•" : shortKeyLabel(item.raw_key ?? "");
    const mapped = (item.mapped_keys ?? [])
      .map((k) =>
        privacyMask && isPlainTypingKey(k) && !item.rule_name ? "•" : shortKeyLabel(k)
      )
      .join(" + ");
    const st = item.state === "down" ? "↓" : "↑";
    const rule = item.rule_name ? ` · ${item.rule_name}` : "";
    return `${raw} ${st}${mapped && mapped !== raw ? ` → ${mapped}` : ""}${rule}`;
  }
  if (item.kind === "gesture") {
    return item.detail ?? (zh ? "触控板手势" : "Trackpad gesture");
  }
  return item.detail ?? (zh ? "边缘穿越" : "Edge crossing");
}

function buildActivityKv(item: InputActivitySummary): Array<[string, string]> {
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
  if (item.raw_key) kv.push(["raw_key", item.raw_key]);
  if (item.mapped_keys && item.mapped_keys.length > 0) {
    kv.push(["mapped_keys", item.mapped_keys.join(", ")]);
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
  onExportDiagnostics,
}) => {
  const t = COPY[locale];
  const zh = locale === "zh";

  const [tab, setTab] = useState<"logs" | "visualizer">("logs");
  const [logViewMode, setLogViewMode] = useState<"structured" | "raw">("structured");
  const [rawFormat, setRawFormat] = useState<"text" | "json">("text");
  const [paused, setPaused] = useState(false);
  const [includeInputInLogs, setIncludeInputInLogs] = useState(true);
  const [privacyMask, setPrivacyMask] = useState(false);
  const [showKeyUp, setShowKeyUp] = useState(false);
  const [expandedKey, setExpandedKey] = useState<string | null>(null);

  // Clean filter bar states
  const [sortAsc, setSortAsc] = useState(true);
  const [timeWindowMs, setTimeWindowMs] = useState<number>(0);
  const [levelFilter, setLevelFilter] = useState<string>("ALL");
  const [typeFilter, setTypeFilter] = useState<string>("all");
  const [channelFilter, setChannelFilter] = useState<string>("all");
  const [sourceFilter, setSourceFilter] = useState<string>("all");
  const [targetFilter, setTargetFilter] = useState<string>("all");
  const [search, setSearch] = useState("");

  const [logs, setLogs] = useState<LogEntrySummary[]>([]);
  const [activity, setActivity] = useState<InputActivitySummary[]>([]);
  const activitySeqRef = useRef<number>(0);
  const scrollContainerRef = useRef<HTMLDivElement | null>(null);
  const autoScrollLockedRef = useRef<boolean>(true);

  // Accurate incremental live visualizer state (idle reset after 900ms, zero center-pull!)
  const appliedBySeqRef = useRef<Map<number, { dx: number; dy: number; count: number }>>(new Map());
  const cursorPosRef = useRef<{ x: number; y: number }>({ x: 0, y: 0 });
  const lastMoveTsRef = useRef<number>(0);
  const [trail, setTrail] = useState<Array<{ x: number; y: number }>>([{ x: 0, y: 0 }]);
  const [velocity, setVelocity] = useState<{ dx: number; dy: number; events: number }>({
    dx: 0,
    dy: 0,
    events: 0,
  });
  const [pressedButtons, setPressedButtons] = useState<Record<string, number>>({});
  const [scrollImpulse, setScrollImpulse] = useState<{
    dx: number;
    dy: number;
    count: number;
    source: string;
    ts: number;
  } | null>(null);
  const [heldKeys, setHeldKeys] = useState<Record<string, number>>({});

  const hostNames = useMemo(() => {
    const map: Record<string, string> = {
      [snapshot.host_id || "local"]: snapshot.host_name || (zh ? "本机" : "Local"),
    };
    for (const p of snapshot.peers) map[p.host_id] = p.host_name;
    for (const k of snapshot.known_peers ?? []) {
      if (!map[k.host_id]) map[k.host_id] = k.host_name;
    }
    return map;
  }, [snapshot, zh]);

  const localId = snapshot.host_id || "local";
  const localLabel = snapshot.host_name || (zh ? "本机" : "Local");
  const hostNameOf = (id?: string | null) => {
    if (!id || id === localId) return localLabel;
    return hostNames[id] ?? id;
  };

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
    const id = window.setInterval(load, 1100);
    return () => {
      cancelled = true;
      window.clearInterval(id);
    };
  }, [inTauri, onFetchLogs, paused, tab]);

  const shouldStreamActivity = !paused && (tab === "visualizer" || includeInputInLogs);

  useEffect(() => {
    if (!shouldStreamActivity) return;
    let cancelled = false;
    let initialSyncDone = false;

    const mergeBatch = (batch: InputActivitySummary[], replayToRadar: boolean) => {
      if (batch.length === 0) return;
      const newestSeq = batch[batch.length - 1].seq;
      activitySeqRef.current = Math.max(activitySeqRef.current, newestSeq);

      const now = Date.now();
      let stepDxSum = 0;
      let stepDySum = 0;
      let stepMoves = 0;

      for (const item of batch) {
        const prev = appliedBySeqRef.current.get(item.seq);
        const stepDx = prev ? item.dx - prev.dx : item.dx;
        const stepDy = prev ? item.dy - prev.dy : item.dy;
        const stepCount = prev ? item.count - prev.count : item.count;
        appliedBySeqRef.current.set(item.seq, {
          dx: item.dx,
          dy: item.dy,
          count: item.count,
        });

        if (!replayToRadar || stepCount <= 0) continue;

        if (item.kind === "mouse_move") {
          stepDxSum += stepDx;
          stepDySum += stepDy;
          stepMoves += stepCount;
        } else if (item.kind === "mouse_button" && item.raw_key) {
          const btn = item.raw_key;
          if (item.state === "down") {
            setPressedButtons((p) => ({ ...p, [btn]: now + 220 }));
          } else {
            setPressedButtons((p) => ({
              ...p,
              [btn]: Math.max(p[btn] ?? 0, now + 140),
            }));
          }
        } else if (item.kind === "scroll") {
          setScrollImpulse({
            dx: stepDx || item.dx,
            dy: stepDy || item.dy,
            count: item.count,
            source: item.source ?? "mouse_wheel",
            ts: now,
          });
        } else if (item.kind === "key" && item.raw_key) {
          const label =
            privacyMask && isPlainTypingKey(item.raw_key) && !item.rule_name
              ? "•"
              : shortKeyLabel(item.raw_key);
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
        const keys = [...appliedBySeqRef.current.keys()].slice(0, 200);
        for (const k of keys) appliedBySeqRef.current.delete(k);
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
        return [...bySeq.values()].sort((a, b) => a.seq - b.seq).slice(-320);
      });
    };

    if (!inTauri) {
      const now = Date.now();
      mergeBatch(
        [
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
        const replay = tab === "visualizer" && initialSyncDone;
        initialSyncDone = true;
        mergeBatch(batch, replay);
      } finally {
        inFlight = false;
      }
    };
    poll();
    const intervalMs = tab === "visualizer" ? 120 : 800;
    const id = window.setInterval(poll, intervalMs);
    return () => {
      cancelled = true;
      window.clearInterval(id);
    };
  }, [inTauri, onFetchInputActivity, privacyMask, shouldStreamActivity, tab]);

  // Clean idle-timeout reset to origin (900ms after motion stops — zero zigzag pull!)
  useEffect(() => {
    if (tab !== "visualizer") return;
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
        let changed = false;
        const next: Record<string, number> = {};
        for (const [k, exp] of Object.entries(prev)) {
          if (exp > now) next[k] = exp;
          else changed = true;
        }
        return changed ? next : prev;
      });
      setHeldKeys((prev) => {
        let changed = false;
        const next: Record<string, number> = {};
        for (const [k, ts] of Object.entries(prev)) {
          if (now - ts < 3500) next[k] = ts;
          else changed = true;
        }
        return changed ? next : prev;
      });
      setScrollImpulse((prev) => (prev && now - prev.ts > 1600 ? null : prev));
    }, 90);
    return () => window.clearInterval(id);
  }, [tab]);

  const allRows = useMemo<StructuredRow[]>(() => {
    const rows: StructuredRow[] = [];

    for (const e of logs) {
      const peerId = e.peer_id ?? "";
      const peerName = peerId ? hostNameOf(peerId) : localLabel;
      const isNetworkOrPeer = Boolean(peerId);
      const count = e.repeat_count ?? 1;
      const channel = inferChannelFromLog(e);
      const parsed = parseDaemonLogStructured(e, channel, zh, hostNameOf);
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
        channel,
        sourceId: localId,
        sourceName: localLabel,
        targetId: isNetworkOrPeer ? peerId : localId,
        targetName: isNetworkOrPeer ? peerName : localLabel,
        count,
        summary: parsed.summary,
        hasHiddenDetail: parsed.hasHiddenDetail,
        kvFields: parsed.kvFields,
        rawLine,
        rawJson: JSON.stringify(e),
      });
    }

    if (includeInputInLogs) {
      for (const a of activity) {
        const type: LogTypeKind = a.direction === "incoming" ? "inject" : "input";
        const sourceId = a.direction === "incoming" ? a.peer_host_id || "remote" : localId;
        const targetId = a.direction === "outgoing" ? a.peer_host_id || "remote" : localId;
        const sourceName = hostNameOf(sourceId);
        const targetName = hostNameOf(targetId);
        const rawLine = `${formatTime(a.last_timestamp_ms ?? a.timestamp_ms)} INFO  [${type}::${
          a.kind
        }] ${sourceName} -> ${targetName} ${
          a.raw_key
            ? `key=${a.raw_key}(${a.state ?? ""})`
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
          summary: describeActivityI18n(a, zh, privacyMask),
          hasHiddenDetail: true,
          kvFields: buildActivityKv(a),
          rawLine,
          rawJson: JSON.stringify(a),
        });
      }
    }

    rows.sort((a, b) => {
      const ta = a.last_timestamp_ms ?? a.timestamp_ms;
      const tb = b.last_timestamp_ms ?? b.timestamp_ms;
      return sortAsc ? ta - tb : tb - ta;
    });
    return rows;
  }, [logs, activity, includeInputInLogs, zh, privacyMask, sortAsc, hostNames, localId, localLabel]);

  const filteredRows = useMemo(() => {
    const cutoff = timeWindowMs > 0 ? Date.now() - timeWindowMs : 0;
    const q = search.trim().toLowerCase();
    return allRows.filter((row) => {
      if (levelFilter !== "ALL" && row.level !== levelFilter) return false;
      if (typeFilter !== "all" && row.type !== typeFilter) return false;
      if (channelFilter !== "all" && row.channel !== channelFilter) return false;
      if (sourceFilter !== "all" && row.sourceId !== sourceFilter) return false;
      if (targetFilter !== "all" && row.targetId !== targetFilter) return false;
      if (cutoff > 0 && (row.last_timestamp_ms ?? row.timestamp_ms) < cutoff) return false;
      if (q) {
        const hay = `${row.summary} ${row.rawLine} ${row.sourceName} ${row.targetName}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }, [
    allRows,
    levelFilter,
    typeFilter,
    channelFilter,
    sourceFilter,
    targetFilter,
    timeWindowMs,
    search,
  ]);

  useEffect(() => {
    if (tab !== "logs" || !sortAsc || !autoScrollLockedRef.current) return;
    const el = scrollContainerRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [filteredRows.length, sortAsc, tab, logViewMode]);

  const handleScrollContainer = () => {
    const el = scrollContainerRef.current;
    if (!el || !sortAsc) return;
    autoScrollLockedRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 36;
  };

  const uniqueHosts = useMemo(() => {
    const map = new Map<string, string>();
    map.set(localId, localLabel);
    for (const p of snapshot.peers) map.set(p.host_id, p.host_name);
    for (const r of allRows) {
      map.set(r.sourceId, r.sourceName);
      map.set(r.targetId, r.targetName);
    }
    return [...map.entries()];
  }, [allRows, localId, localLabel, snapshot.peers]);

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

  const handleClear = async () => {
    setLogs([]);
    setActivity([]);
    setExpandedKey(null);
    setTrail([{ x: 0, y: 0 }]);
    setVelocity({ dx: 0, dy: 0, events: 0 });
    setHeldKeys({});
    setPressedButtons({});
    setScrollImpulse(null);
    appliedBySeqRef.current.clear();
    activitySeqRef.current = 0;
    if (inTauri) await onClearLogs();
  };

  const handleCopy = async () => {
    const text =
      logViewMode === "raw"
        ? filteredRows.map((r) => (rawFormat === "json" ? r.rawJson : r.rawLine)).join("\n")
        : filteredRows
            .map(
              (r) =>
                `[${formatTime(r.last_timestamp_ms ?? r.timestamp_ms)}] [${r.level}] [${r.type}/${
                  r.channel
                }] ${r.sourceName} → ${r.targetName} | ${r.summary}${
                  r.count > 1 ? ` (×${r.count})` : ""
                }`
            )
            .join("\n");
    try {
      await navigator.clipboard.writeText(text || "(empty)");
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

  const filterSelectClass =
    "rounded-md border border-[var(--border-hairline)] bg-[var(--bg-input)] px-2 py-1 text-[11.5px] text-[var(--text-primary)] focus:outline-none focus:border-[var(--accent)] cursor-pointer";

  const activeHeldList = Object.keys(heldKeys);

  return (
    <div className="max-w-[1040px] mx-auto flex flex-col h-full gap-3">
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
        <div className="flex-1 min-h-0 flex flex-col gap-2.5">
          {/* Clean 2-Line Toolbar + Dedicated Filter Pills (no cramped truncated column headers!) */}
          <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] p-2.5 space-y-2">
            <div className="flex flex-wrap items-center gap-2">
              <AppleSegmented<"structured" | "raw">
                size="sm"
                value={logViewMode}
                onChange={setLogViewMode}
                options={[
                  { value: "structured", label: zh ? "结构化视图" : "Structured" },
                  { value: "raw", label: zh ? "原始日志" : "Raw Logs" },
                ]}
              />

              {logViewMode === "raw" && (
                <AppleSegmented<"text" | "json">
                  size="sm"
                  value={rawFormat}
                  onChange={setRawFormat}
                  options={[
                    { value: "text", label: "TEXT" },
                    { value: "json", label: "JSON" },
                  ]}
                />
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

              <button
                type="button"
                onClick={() => setPrivacyMask((v) => !v)}
                className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] px-2 py-1 text-[11.5px] text-[var(--text-secondary)] cursor-pointer"
              >
                {privacyMask ? <EyeOff className="w-3 h-3" /> : <Eye className="w-3 h-3" />}
                {privacyMask ? (zh ? "已遮蔽字符" : "Masked") : zh ? "显示按键名" : "Plain Keys"}
              </button>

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

            {/* Clean Adaptive Filter Row */}
            <div className="flex flex-wrap items-center gap-1.5 pt-1 border-t border-[var(--border-hairline)]">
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

              <select
                aria-label="Type"
                value={typeFilter}
                onChange={(e) => setTypeFilter(e.target.value)}
                className={filterSelectClass}
              >
                <option value="all">{zh ? "全部类型" : "All Types"}</option>
                <option value="system">{zh ? "系统" : "System"}</option>
                <option value="input">{zh ? "输入" : "Input"}</option>
                <option value="inject">{zh ? "注入" : "Inject"}</option>
              </select>

              <select
                aria-label="Channel"
                value={channelFilter}
                onChange={(e) => setChannelFilter(e.target.value)}
                className={filterSelectClass}
              >
                <option value="all">{zh ? "全部通道" : "All Channels"}</option>
                {(Object.keys(channelLabels) as ChannelKind[]).map((ch) => (
                  <option key={ch} value={ch}>
                    {channelLabels[ch]}
                  </option>
                ))}
              </select>

              <select
                aria-label="Source"
                value={sourceFilter}
                onChange={(e) => setSourceFilter(e.target.value)}
                className={filterSelectClass}
              >
                <option value="all">{zh ? "全部来源" : "Any Source"}</option>
                {uniqueHosts.map(([id, name]) => (
                  <option key={id} value={id}>
                    {zh ? `来源: ${name}` : `From: ${name}`}
                  </option>
                ))}
              </select>

              <select
                aria-label="Target"
                value={targetFilter}
                onChange={(e) => setTargetFilter(e.target.value)}
                className={filterSelectClass}
              >
                <option value="all">{zh ? "全部目标" : "Any Target"}</option>
                {uniqueHosts.map(([id, name]) => (
                  <option key={id} value={id}>
                    {zh ? `目标: ${name}` : `To: ${name}`}
                  </option>
                ))}
              </select>

              <select
                aria-label="Time Window"
                value={timeWindowMs}
                onChange={(e) => setTimeWindowMs(Number(e.target.value))}
                className={filterSelectClass}
              >
                <option value={0}>{zh ? "全部时间" : "All Time"}</option>
                <option value={60_000}>{zh ? "近 1 分钟" : "Last 1m"}</option>
                <option value={300_000}>{zh ? "近 5 分钟" : "Last 5m"}</option>
                <option value={1_800_000}>{zh ? "近 30 分钟" : "Last 30m"}</option>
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

          {/* Adaptive Structured Table with Expandable KV Details OR Raw Console */}
          <div className="flex-1 min-h-[300px] rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] overflow-hidden flex flex-col">
            {logViewMode === "structured" ? (
              <div
                ref={scrollContainerRef}
                onScroll={handleScrollContainer}
                className="flex-1 overflow-auto"
              >
                <table className="w-full text-left border-collapse text-[11.5px]">
                  <thead className="sticky top-0 z-10 bg-[var(--bg-card-subtle)] border-b border-[var(--border-hairline)] text-[11px] font-semibold text-[var(--text-secondary)]">
                    <tr>
                      <th className="px-3 py-2 whitespace-nowrap">{zh ? "时间" : "Time"}</th>
                      <th className="px-2 py-2 whitespace-nowrap">{zh ? "级别" : "Level"}</th>
                      <th className="px-2 py-2 whitespace-nowrap">{zh ? "类型 / 通道" : "Category"}</th>
                      <th className="px-2 py-2 whitespace-nowrap">{zh ? "来源 → 目标" : "Route"}</th>
                      <th className="px-3 py-2 w-full">{zh ? "事件摘要（点击展开 KV 详情）" : "Summary (click for KV details)"}</th>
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
                      filteredRows.map((row) => {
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
                                <span
                                  className={`text-[10.5px] font-medium px-1.5 py-0.5 rounded ${lvlClass}`}
                                >
                                  {levelLabel(row.level)}
                                </span>
                              </td>
                              <td className="px-2 py-1.5 whitespace-nowrap">
                                <div className="inline-flex items-center gap-1">
                                  <span
                                    className={`text-[10.5px] font-medium px-1.5 py-0.5 rounded ${typeClass}`}
                                  >
                                    {typeLabel(row.type)}
                                  </span>
                                  <span className="text-[11px] text-[var(--text-secondary)]">
                                    {channelLabels[row.channel]}
                                  </span>
                                </div>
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
                      })
                    )}
                  </tbody>
                </table>
              </div>
            ) : (
              <div
                ref={scrollContainerRef}
                onScroll={handleScrollContainer}
                className="flex-1 overflow-auto p-3 font-mono text-[11px] leading-relaxed space-y-1 bg-[var(--bg-canvas)]"
              >
                {filteredRows.length === 0 ? (
                  <div className="py-12 text-center text-[var(--text-tertiary)] font-sans text-[12.5px]">
                    {t.activity.emptyLogs}
                  </div>
                ) : (
                  filteredRows.map((row) => (
                    <div
                      key={row.key}
                      className="text-[var(--text-primary)] break-all hover:bg-[var(--bg-card)] px-1.5 py-0.5 rounded"
                    >
                      {rawFormat === "json" ? row.rawJson : row.rawLine}
                    </div>
                  ))
                )}
              </div>
            )}

            <div className="px-3.5 py-1.5 border-t border-[var(--border-hairline)] bg-[var(--bg-card-subtle)] flex items-center justify-between text-[11px] text-[var(--text-tertiary)]">
              <span className="inline-flex items-center gap-1.5">
                {logViewMode === "structured" ? (
                  <Table2 className="w-3.5 h-3.5" />
                ) : (
                  <Code2 className="w-3.5 h-3.5" />
                )}
                {zh
                  ? `共 ${filteredRows.length} 条 · 本机与远程移动/滚动均按 250ms 聚合`
                  : `${filteredRows.length} entries · local & injected motion coalesced in 250ms buckets`}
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
      )}

      {tab === "visualizer" && (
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
                onClick={() => setPrivacyMask((v) => !v)}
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
            {/* Left: Smooth Pointer & Trackpad Radar (zero center pull while moving, clean 900ms idle reset) */}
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
                  <line
                    x1="-110"
                    y1="0"
                    x2="110"
                    y2="0"
                    stroke="var(--border-hairline)"
                    strokeWidth="0.7"
                  />
                  <line
                    x1="0"
                    y1="-70"
                    x2="0"
                    y2="70"
                    stroke="var(--border-hairline)"
                    strokeWidth="0.7"
                  />
                  <circle
                    cx="0"
                    cy="0"
                    r="34"
                    fill="none"
                    stroke="var(--border-hairline)"
                    strokeDasharray="3 3"
                    strokeWidth="0.7"
                  />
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
                    <circle
                      cx={trail[trail.length - 1].x}
                      cy={trail[trail.length - 1].y}
                      r="5"
                      fill="var(--accent)"
                    />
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
                    <span className="text-[var(--accent)] font-semibold">
                      ×{scrollImpulse.count}
                    </span>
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

            {/* Right: Key Translation Pipeline */}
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
      )}
    </div>
  );
};
