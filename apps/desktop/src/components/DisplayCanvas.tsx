import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowRight,
  Check,
  Copy,
  Lock,
  Maximize2,
  Monitor,
  RotateCcw,
  Save,
  Undo2,
  Unlock,
} from "lucide-react";
import { COPY, type Locale } from "../i18n";
import type { DisplayNode, OsKind, RemotePeerSummary } from "../types";
import { findCrossHostSeams, snapDisplayGroup, type SnapGuide } from "../utils/snap";
import { PageHeader } from "./AppleControls";

interface DisplayCanvasProps {
  locale: Locale;
  isDark: boolean;
  localHostId: string;
  localHostName: string;
  localOs: OsKind;
  pairCode: string;
  activeHostId: string | null;
  cursorLocked: boolean;
  peers: RemotePeerSummary[];
  pausedHostIds?: string[];
  displays: DisplayNode[];
  hostMeta: Record<string, { name: string; os: OsKind; colorIndex: number }>;
  onCommitBatchOrigins: (
    updates: Array<{ hostId: string; displayId: string; xMm: number; yMm: number }>
  ) => Promise<boolean>;
  onResetLayout: () => void;
  onSwitchHost: (targetHostId?: string | null) => void;
  onToggleLock: () => void;
  onGoToDevices: () => void;
}

// Distinct, rich, theme-balanced per-host color palettes so every computer's screens are instantly recognizable
const HOST_THEMES = [
  {
    id: "host-0",
    accent: "#2563eb",
    lightTop: "#eff6ff",
    lightBottom: "#dbeafe",
    lightBorder: "#60a5fa",
    lightText: "#1e3a8a",
    lightSub: "#3b65b0",
    darkTop: "#1e2f4d",
    darkBottom: "#17253e",
    darkBorder: "#3b82f6",
    darkText: "#eff6ff",
    darkSub: "#93c5fd",
  },
  {
    id: "host-1",
    accent: "#059669",
    lightTop: "#ecfdf5",
    lightBottom: "#d1fae5",
    lightBorder: "#34d399",
    lightText: "#064e3b",
    lightSub: "#0f766e",
    darkTop: "#133529",
    darkBottom: "#0e281f",
    darkBorder: "#10b981",
    darkText: "#ecfdf5",
    darkSub: "#6ee7b7",
  },
  {
    id: "host-2",
    accent: "#7c3aed",
    lightTop: "#f5f3ff",
    lightBottom: "#ede9fe",
    lightBorder: "#a78bfa",
    lightText: "#4c1d95",
    lightSub: "#6d28d9",
    darkTop: "#281e45",
    darkBottom: "#1f1736",
    darkBorder: "#8b5cf6",
    darkText: "#f5f3ff",
    darkSub: "#c4b5fd",
  },
  {
    id: "host-3",
    accent: "#d97706",
    lightTop: "#fffbeb",
    lightBottom: "#fef3c7",
    lightBorder: "#fbbf24",
    lightText: "#78350f",
    lightSub: "#b45309",
    darkTop: "#362712",
    darkBottom: "#291d0d",
    darkBorder: "#f59e0b",
    darkText: "#fffbeb",
    darkSub: "#fcd34d",
  },
];

function formatPairCode(code: string): string {
  const digits = code.replace(/\s+/g, "");
  if (digits.length === 6) return `${digits.slice(0, 3)} ${digits.slice(3)}`;
  return code || "------";
}

export const DisplayCanvas: React.FC<DisplayCanvasProps> = ({
  locale,
  isDark,
  localHostId,
  localHostName,
  localOs,
  pairCode,
  activeHostId,
  cursorLocked,
  peers,
  pausedHostIds = [],
  displays,
  hostMeta,
  onCommitBatchOrigins,
  onResetLayout,
  onSwitchHost,
  onToggleLock,
  onGoToDevices,
}) => {
  const t = COPY[locale];
  const zh = locale === "zh";
  const svgRef = useRef<SVGSVGElement | null>(null);

  // Rigid-group drag state: dragging any display moves ALL online displays of that host together!
  const [draggingHostId, setDraggingHostId] = useState<string | null>(null);
  const dragStartRef = useRef<{
    ptX: number;
    ptY: number;
    baseGroup: DisplayNode[];
    lockedViewBox: { x: number; y: number; w: number; h: number };
  } | null>(null);

  // Unsaved draft overrides so users can preview positions & crossing seams BEFORE committing!
  const [draftPositions, setDraftPositions] = useState<Record<string, { x: number; y: number }>>({});
  const [saving, setSaving] = useState(false);
  const [guides, setGuides] = useState<SnapGuide[]>([]);
  const [zoomPad, setZoomPad] = useState<number>(125);
  const [copiedCode, setCopiedCode] = useState(false);

  const onlineKeys = useMemo(
    () =>
      new Set(
        displays
          .filter((d) => d.online !== false)
          .map((d) => `${d.host_id}:${d.display_id}`)
      ),
    [displays]
  );

  const hasDraft = useMemo(
    () => Object.keys(draftPositions).some((k) => onlineKeys.has(k)),
    [draftPositions, onlineKeys]
  );

  const handleCopyCode = async () => {
    try {
      await navigator.clipboard.writeText(pairCode);
      setCopiedCode(true);
      window.setTimeout(() => setCopiedCode(false), 1600);
    } catch {
      // ignore
    }
  };

  const effectiveDisplays = useMemo(() => {
    return displays.map((d) => {
      if (d.online === false) return d;
      const key = `${d.host_id}:${d.display_id}`;
      const draft = draftPositions[key];
      if (!draft) return d;
      return { ...d, canvas_origin_mm: draft };
    });
  }, [displays, draftPositions]);

  const computedViewBox = useMemo(() => {
    if (effectiveDisplays.length === 0) {
      return { x: -300, y: -200, w: 900, h: 600 };
    }
    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    for (const d of effectiveDisplays) {
      minX = Math.min(minX, d.canvas_origin_mm.x);
      minY = Math.min(minY, d.canvas_origin_mm.y);
      maxX = Math.max(maxX, d.canvas_origin_mm.x + d.physical_mm.width_mm);
      maxY = Math.max(maxY, d.canvas_origin_mm.y + d.physical_mm.height_mm);
    }
    const pad = zoomPad;
    const w = Math.max(580, maxX - minX + pad * 2);
    const h = Math.max(400, maxY - minY + pad * 2);
    return { x: minX - pad, y: minY - pad, w, h };
  }, [effectiveDisplays, zoomPad]);

  // Freeze viewBox while actively dragging so moving outward never oscillates pointer coordinates.
  const viewBox =
    draggingHostId && dragStartRef.current ? dragStartRef.current.lockedViewBox : computedViewBox;

  const seams = useMemo(() => findCrossHostSeams(effectiveDisplays), [effectiveDisplays]);

  const clientToMm = (
    clientX: number,
    clientY: number,
    box: { x: number; y: number; w: number; h: number } = viewBox
  ) => {
    const svg = svgRef.current;
    if (!svg) return { x: 0, y: 0 };
    const rect = svg.getBoundingClientRect();
    const scale = Math.min(rect.width / box.w, rect.height / box.h);
    const renderedW = box.w * scale;
    const renderedH = box.h * scale;
    const offsetX = rect.left + (rect.width - renderedW) / 2;
    const offsetY = rect.top + (rect.height - renderedH) / 2;
    return {
      x: box.x + (clientX - offsetX) / scale,
      y: box.y + (clientY - offsetY) / scale,
    };
  };

  const handlePointerDown = (e: React.PointerEvent, node: DisplayNode) => {
    if (node.online === false) return;
    // Capture on the persistent <svg> container (not the <g> tile) so hot-unplugging
    // the tile mid-drag can never lose pointerup/pointercancel events.
    svgRef.current?.setPointerCapture(e.pointerId);
    const lockedBox = computedViewBox;
    const pt = clientToMm(e.clientX, e.clientY, lockedBox);
    const group = effectiveDisplays.filter(
      (d) => d.host_id === node.host_id && d.online !== false
    );
    setDraggingHostId(node.host_id);
    dragStartRef.current = {
      ptX: pt.x,
      ptY: pt.y,
      baseGroup: group,
      lockedViewBox: lockedBox,
    };
  };

  // Cancel any active drag if the dragged host goes offline or its online monitor set
  // changes (hot-plug/unplug) so rigid groups never split and viewBox never freezes.
  const draggedOnlineSig = useMemo(() => {
    if (!draggingHostId) return "";
    return displays
      .filter((d) => d.host_id === draggingHostId && d.online !== false)
      .map((d) => d.display_id)
      .sort()
      .join("\u0000");
  }, [displays, draggingHostId]);

  useEffect(() => {
    if (!draggingHostId || !dragStartRef.current) return;
    const startSig = dragStartRef.current.baseGroup
      .map((d) => d.display_id)
      .sort()
      .join("\u0000");
    if (!draggedOnlineSig || draggedOnlineSig !== startSig) {
      setDraggingHostId(null);
      dragStartRef.current = null;
      setGuides([]);
    }
  }, [draggingHostId, draggedOnlineSig]);

  const handlePointerMove = (e: React.PointerEvent) => {
    const start = dragStartRef.current;
    if (!draggingHostId || !start) return;
    const pt = clientToMm(e.clientX, e.clientY, start.lockedViewBox);
    const rawDx = pt.x - start.ptX;
    const rawDy = pt.y - start.ptY;
    const otherHosts = effectiveDisplays.filter(
      (d) => d.host_id !== draggingHostId && d.online !== false
    );
    const baseGroup = start.baseGroup;
    const snapped = snapDisplayGroup(baseGroup, rawDx, rawDy, otherHosts);

    setDraftPositions((prev) => {
      const next = { ...prev };
      for (const n of baseGroup) {
        const key = `${n.host_id}:${n.display_id}`;
        next[key] = {
          x: Math.round((n.canvas_origin_mm.x + snapped.dx) * 10) / 10,
          y: Math.round((n.canvas_origin_mm.y + snapped.dy) * 10) / 10,
        };
      }
      return next;
    });
    setGuides(snapped.guides);
  };

  const handlePointerUp = () => {
    if (!draggingHostId) return;
    setDraggingHostId(null);
    dragStartRef.current = null;
    setGuides([]);
  };

  const handleSaveDraft = async () => {
    const liveKeys = new Set(
      displays.filter((d) => d.online !== false).map((d) => `${d.host_id}:${d.display_id}`)
    );
    const beforeSave = new Map(Object.entries(draftPositions));
    const entries = [...beforeSave.entries()].filter(([key]) => liveKeys.has(key));
    if (entries.length === 0) {
      setDraftPositions({});
      return;
    }
    setSaving(true);
    try {
      const updates = entries.map(([key, pos]) => {
        const sepIdx = key.indexOf(":");
        return {
          hostId: key.slice(0, sepIdx),
          displayId: key.slice(sepIdx + 1),
          xMm: pos.x,
          yMm: pos.y,
        };
      });
      if (await onCommitBatchOrigins(updates)) {
        // Prune all pre-save draft entries (including stale offline drafts) while
        // preserving any concurrent drags created while the save was in flight.
        setDraftPositions((current) =>
          Object.fromEntries(
            Object.entries(current).filter(
              ([key, pos]) => beforeSave.get(key) !== pos
            )
          )
        );
      }
    } finally {
      setSaving(false);
    }
  };

  const handleDiscardDraft = () => {
    setDraftPositions({});
    setGuides([]);
  };

  // Unique host legend chips
  const hostLegend = useMemo(() => {
    const seen = new Map<string, { name: string; color: string; count: number }>();
    for (const d of effectiveDisplays) {
      const meta = hostMeta[d.host_id] ?? { name: d.host_id, os: "MacOS" as OsKind, colorIndex: 0 };
      const theme = HOST_THEMES[meta.colorIndex % HOST_THEMES.length];
      const existing = seen.get(d.host_id);
      if (existing) existing.count += 1;
      else seen.set(d.host_id, { name: meta.name, color: theme.accent, count: 1 });
    }
    return [...seen.entries()];
  }, [effectiveDisplays, hostMeta]);

  return (
    <div className="flex flex-col h-full gap-3.5">
      <PageHeader
        title={t.displays.title}
        subtitle={
          zh
            ? "同一设备的多个显示器会保持系统相对位置整体移动；拖好后点击保存即可同步到所有设备。"
            : "Multiple displays of the same computer move together as a rigid group. Preview crossing seams, then save to sync."
        }
        right={
          <div className="flex items-center gap-2">
            {hasDraft ? (
              <>
                <button
                  type="button"
                  onClick={handleDiscardDraft}
                  className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] px-2.5 py-1.5 text-[12px] font-medium text-[var(--text-primary)] transition cursor-pointer"
                >
                  <Undo2 className="w-3.5 h-3.5 text-[var(--text-secondary)]" />
                  {zh ? "重置为上次保存" : "Revert"}
                </button>
                <button
                  type="button"
                  disabled={saving}
                  onClick={handleSaveDraft}
                  className="inline-flex items-center gap-1.5 rounded-lg bg-[var(--accent)] hover:bg-[var(--accent-hover)] disabled:opacity-50 px-3 py-1.5 text-[12px] font-medium text-white transition cursor-pointer"
                >
                  <Save className="w-3.5 h-3.5" />
                  {saving ? (zh ? "保存中…" : "Saving…") : zh ? "保存并同步" : "Save & Sync"}
                </button>
              </>
            ) : (
              <button
                type="button"
                onClick={() => {
                  setDraftPositions({});
                  setGuides([]);
                  onResetLayout();
                }}
                className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] px-2.5 py-1.5 text-[12px] font-medium text-[var(--text-primary)] transition cursor-pointer"
              >
                <RotateCcw className="w-3.5 h-3.5 text-[var(--text-secondary)]" />
                {zh ? "恢复默认排列" : "Default Layout"}
              </button>
            )}
            <button
              type="button"
              onClick={() => setZoomPad((p) => (p === 125 ? 220 : 125))}
              className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] px-2.5 py-1.5 text-[12px] font-medium text-[var(--text-primary)] transition cursor-pointer"
            >
              <Maximize2 className="w-3.5 h-3.5 text-[var(--text-secondary)]" />
              {zoomPad === 125 ? t.displays.zoomOutBtn : t.displays.fitBtn}
            </button>
          </div>
        }
      />

      {peers.length === 0 && (
        <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] px-4 py-2.5 flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-3 min-w-0">
            <span className="text-[12.5px] text-[var(--text-secondary)]">
              {t.displays.quickPairHint}
            </span>
            <span className="font-mono text-[14px] font-semibold tracking-[0.14em] px-2.5 py-0.5 rounded-md bg-[var(--bg-input)] border border-[var(--border-hairline)] text-[var(--text-primary)]">
              {formatPairCode(pairCode) || "—"}
            </span>
            <button
              type="button"
              disabled={!pairCode}
              onClick={handleCopyCode}
              className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[11.5px] font-medium text-[var(--text-primary)] px-2 py-1 transition cursor-pointer"
            >
              {copiedCode ? (
                <Check className="w-3 h-3 text-[var(--green)]" />
              ) : (
                <Copy className="w-3 h-3" />
              )}
              {copiedCode ? t.devices.copied : t.devices.copy}
            </button>
          </div>
          <button
            type="button"
            onClick={onGoToDevices}
            className="inline-flex items-center gap-1 text-[12px] font-medium text-[var(--accent)] hover:underline cursor-pointer"
          >
            {t.displays.goToDevices}
            <ArrowRight className="w-3.5 h-3.5" />
          </button>
        </div>
      )}

      {/* Color-Coded Multi-Host Display Stage */}
      <div className="relative flex-1 min-h-[340px] rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] overflow-hidden flex flex-col">
        {/* Subtle Host Color Legend Overlay */}
        {hostLegend.length > 0 && (
          <div className="px-4 py-2 border-b border-[var(--border-hairline)] bg-[var(--bg-card)]/90 flex flex-wrap items-center justify-between gap-2 text-[11.5px]">
            <div className="flex flex-wrap items-center gap-3">
              {hostLegend.map(([id, info]) => (
                <span
                  key={id}
                  className="inline-flex items-center gap-1.5 font-medium text-[var(--text-primary)]"
                >
                  <span
                    className="w-2.5 h-2.5 rounded-sm shrink-0"
                    style={{ backgroundColor: info.color }}
                  />
                  <span>{info.name}</span>
                  <span className="text-[var(--text-tertiary)]">
                    ({info.count} {zh ? "屏" : info.count === 1 ? "display" : "displays"})
                  </span>
                </span>
              ))}
            </div>
            <div className="inline-flex items-center gap-1.5 text-[var(--text-secondary)]">
              <span className="inline-block w-4 h-1 rounded-full bg-[#f97316]" />
              <span>{zh ? "高亮橙线 = 可穿越边缘" : "Orange edge = crossing corridor"}</span>
            </div>
          </div>
        )}

        <svg
          ref={svgRef}
          viewBox={`${viewBox.x} ${viewBox.y} ${viewBox.w} ${viewBox.h}`}
          preserveAspectRatio="xMidYMid meet"
          className="w-full flex-1 touch-none"
          onPointerMove={handlePointerMove}
          onPointerUp={handlePointerUp}
          onPointerCancel={handlePointerUp}
          onLostPointerCapture={handlePointerUp}
        >
          <defs>
            <pattern id="mm-dot-grid" width="44" height="44" patternUnits="userSpaceOnUse">
              <circle cx="1.5" cy="1.5" r="1.2" fill="var(--grid-dot)" />
            </pattern>
            {HOST_THEMES.map((th) => (
              <linearGradient key={th.id} id={th.id} x1="0%" y1="0%" x2="0%" y2="100%">
                <stop offset="0%" stopColor={isDark ? th.darkTop : th.lightTop} />
                <stop offset="100%" stopColor={isDark ? th.darkBottom : th.lightBottom} />
              </linearGradient>
            ))}
            <filter id="tile-elev" x="-12%" y="-12%" width="124%" height="130%">
              <feDropShadow dx="0" dy="6" stdDeviation="7" floodColor="#0f172a" floodOpacity="0.14" />
            </filter>
            <filter id="seam-glow" x="-60%" y="-60%" width="220%" height="220%">
              <feGaussianBlur stdDeviation="5" result="blur" />
              <feMerge>
                <feMergeNode in="blur" />
                <feMergeNode in="SourceGraphic" />
              </feMerge>
            </filter>
          </defs>

          <rect
            x={viewBox.x - 1000}
            y={viewBox.y - 1000}
            width={viewBox.w + 2000}
            height={viewBox.h + 2000}
            fill="url(#mm-dot-grid)"
          />

          {guides.map((g, idx) =>
            g.orientation === "vertical" ? (
              <line
                key={`gv-${idx}`}
                x1={g.posMm}
                y1={g.startMm}
                x2={g.posMm}
                y2={g.endMm}
                stroke="var(--accent)"
                strokeWidth="2"
                strokeDasharray="6 6"
                opacity="0.8"
              />
            ) : (
              <line
                key={`gh-${idx}`}
                x1={g.startMm}
                y1={g.posMm}
                x2={g.endMm}
                y2={g.posMm}
                stroke="var(--accent)"
                strokeWidth="2"
                strokeDasharray="6 6"
                opacity="0.8"
              />
            )
          )}

          {effectiveDisplays.map((node) => {
            const key = `${node.host_id}:${node.display_id}`;
            const meta = hostMeta[node.host_id] ?? {
              name: node.host_id,
              os: "MacOS" as OsKind,
              colorIndex: 0,
            };
            const theme = HOST_THEMES[meta.colorIndex % HOST_THEMES.length];
            const isDragging = draggingHostId === node.host_id;
            const isActiveHost = node.host_id === activeHostId;
            const isLocal = node.host_id === localHostId;
            const { x, y } = node.canvas_origin_mm;
            const { width_mm: w, height_mm: h } = node.physical_mm;
            const localTag = localOs === "Windows" ? t.status.thisPc : t.status.thisMac;
            const borderCol = isDark ? theme.darkBorder : theme.lightBorder;
            const textCol = isDark ? theme.darkText : theme.lightText;
            const subCol = isDark ? theme.darkSub : theme.lightSub;

            return (
              <g
                key={key}
                transform={`translate(${x}, ${y})`}
                onPointerDown={(e) => handlePointerDown(e, node)}
                className={
                  node.online === false
                    ? "cursor-default"
                    : isDragging
                    ? "cursor-grabbing"
                    : "cursor-grab"
                }
                filter="url(#tile-elev)"
                opacity={node.online === false ? 0.45 : 1}
              >
                {isActiveHost && (
                  <rect
                    x={-5}
                    y={-5}
                    width={w + 10}
                    height={h + 10}
                    rx={17}
                    fill="none"
                    stroke={theme.accent}
                    strokeWidth={3.5}
                    opacity={0.9}
                  />
                )}

                <rect
                  x={0}
                  y={0}
                  width={w}
                  height={h}
                  rx={12}
                  fill={`url(#${theme.id})`}
                  stroke={isDragging ? theme.accent : borderCol}
                  strokeWidth={isDragging ? 3 : 2}
                />

                {/* Top color identity ribbon */}
                <rect
                  x={0}
                  y={0}
                  width={w}
                  height={10}
                  rx={6}
                  fill={theme.accent}
                  opacity={0.85}
                />

                {/* Host badge */}
                <circle cx={20} cy={32} r={4.5} fill={theme.accent} />
                <text x={31} y={37} fill={textCol} fontSize="13.5" fontWeight="700">
                  {meta.name}
                  {isLocal ? ` · ${localTag}` : ""}
                </text>

                <text
                  x={w / 2}
                  y={h / 2 + 6}
                  textAnchor="middle"
                  fill={textCol}
                  fontSize={w < 360 ? "17" : "22"}
                  fontWeight="700"
                >
                  {node.name}
                </text>
                <text
                  x={w / 2}
                  y={h / 2 + 30}
                  textAnchor="middle"
                  fill={subCol}
                  fontSize="12.5"
                  fontWeight="600"
                >
                  {node.online === false
                    ? pausedHostIds.includes(node.host_id)
                      ? zh
                        ? "已暂停"
                        : "Paused"
                      : zh
                      ? "离线"
                      : "Offline"
                    : `${node.logical_rect.width} × ${node.logical_rect.height}`}
                </text>
              </g>
            );
          })}

          {/* High-contrast white-cased vivid orange crossing corridors with crisp vector double-arrows */}
          {seams.map((s) => {
            const mx = (s.x1 + s.x2) / 2;
            const my = (s.y1 + s.y2) / 2;
            const isVertical = s.orientation === "vertical";
            return (
              <g key={s.id}>
                {/* Crisp white outer halo for unmistakable contrast on light & dark panels */}
                <line
                  x1={s.x1}
                  y1={s.y1}
                  x2={s.x2}
                  y2={s.y2}
                  stroke="#ffffff"
                  strokeWidth="15"
                  strokeLinecap="round"
                  opacity="0.92"
                />
                {/* Soft warm glow */}
                <line
                  x1={s.x1}
                  y1={s.y1}
                  x2={s.x2}
                  y2={s.y2}
                  stroke="#f97316"
                  strokeWidth="13"
                  strokeLinecap="round"
                  opacity="0.35"
                  filter="url(#seam-glow)"
                />
                {/* Vivid high-contrast core seam */}
                <line
                  x1={s.x1}
                  y1={s.y1}
                  x2={s.x2}
                  y2={s.y2}
                  stroke="#ea580c"
                  strokeWidth="8.5"
                  strokeLinecap="round"
                />
                {/* Large crisp vector bi-directional arrow badge */}
                <g transform={`translate(${mx}, ${my})`}>
                  <circle r="21" fill="#ea580c" stroke="#ffffff" strokeWidth="4" />
                  {isVertical ? (
                    <path
                      d="M -9 0 L 9 0 M -4 -6 L -10 0 L -4 6 M 4 -6 L 10 0 L 4 6"
                      fill="none"
                      stroke="#ffffff"
                      strokeWidth="3.2"
                      strokeLinecap="round"
                      strokeLinejoin="round"
                    />
                  ) : (
                    <path
                      d="M 0 -9 L 0 9 M -6 -4 L 0 -10 L 6 -4 M -6 4 L 0 10 L 6 4"
                      fill="none"
                      stroke="#ffffff"
                      strokeWidth="3.2"
                      strokeLinecap="round"
                      strokeLinejoin="round"
                    />
                  )}
                </g>
              </g>
            );
          })}

          {/* Subtle ghost placeholder ONLY when no other computer (online OR remembered offline) exists on the canvas */}
          {peers.length === 0 &&
            effectiveDisplays.length > 0 &&
            effectiveDisplays.every((d) => d.host_id === localHostId) &&
            (() => {
              const anchor = effectiveDisplays[effectiveDisplays.length - 1];
              const gx = anchor.canvas_origin_mm.x + anchor.physical_mm.width_mm + 24;
              const gy = anchor.canvas_origin_mm.y;
              const gw = Math.max(260, Math.min(380, anchor.physical_mm.width_mm));
              const gh = anchor.physical_mm.height_mm;
              return (
                <g
                  transform={`translate(${gx}, ${gy})`}
                  onClick={onGoToDevices}
                  className="cursor-pointer"
                >
                  <rect
                    x={0}
                    y={0}
                    width={gw}
                    height={gh}
                    rx={12}
                    fill="none"
                    stroke="var(--border-strong)"
                    strokeWidth={2}
                    strokeDasharray="10 8"
                  />
                  <text
                    x={gw / 2}
                    y={gh / 2 - 4}
                    textAnchor="middle"
                    fill="var(--text-secondary)"
                    fontSize="16"
                    fontWeight="600"
                  >
                    {zh ? "+ 连接另一台电脑" : "+ Connect another computer"}
                  </text>
                  <text
                    x={gw / 2}
                    y={gh / 2 + 20}
                    textAnchor="middle"
                    fill="var(--text-tertiary)"
                    fontSize="12"
                  >
                    {zh ? "点击前往「设备与连接」" : "Open Devices & Links"}
                  </text>
                </g>
              );
            })()}
        </svg>

        <div className="px-4 py-2 border-t border-[var(--border-hairline)] bg-[var(--bg-card)] flex flex-wrap items-center justify-between gap-2 text-[11.5px]">
          <div className="flex items-center gap-2">
            <span
              className={`inline-block w-2 h-2 rounded-full ${
                hasDraft ? "bg-[#f97316]" : "bg-[var(--green)]"
              }`}
            />
            <span
              className={
                hasDraft ? "text-[var(--amber)] font-medium" : "text-[var(--text-secondary)]"
              }
            >
              {hasDraft
                ? zh
                  ? "预览模式（未保存）· 确认穿越边无误后点击右上角「保存并同步」"
                  : "Previewing unsaved changes · Click “Save & Sync” above to apply"
                : zh
                ? "已同步布局"
                : "Layout synced"}
            </span>
          </div>
          <span className="font-semibold text-[var(--text-primary)]">
            {t.displays.seamsCount(seams.length)}
          </span>
        </div>
      </div>

      {/* Quick Focus & Lock Strip */}
      <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] px-3.5 py-2.5 flex flex-wrap items-center justify-between gap-2.5">
        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            onClick={() => onSwitchHost(localHostId)}
            className={`inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1 text-[12px] font-medium transition cursor-pointer ${
              activeHostId === localHostId
                ? "bg-[var(--accent)] text-white"
                : "bg-[var(--bg-input)] text-[var(--text-primary)] hover:opacity-85"
            }`}
          >
            <Monitor className="w-3.5 h-3.5" />
            {localHostName}
          </button>

          {peers.map((peer) => {
            const active = activeHostId === peer.host_id;
            const disabled = peer.direction === "incoming-only";
            return (
              <button
                key={peer.host_id}
                type="button"
                disabled={disabled}
                onClick={() => onSwitchHost(peer.host_id)}
                title={
                  disabled
                    ? zh
                      ? "该设备设为「仅它控制本机」，无法从本机主动切入"
                      : "Receive-only peer cannot be controlled from this computer"
                    : undefined
                }
                className={`inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1 text-[12px] font-medium transition cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed ${
                  active
                    ? "bg-[var(--accent)] text-white"
                    : "bg-[var(--bg-input)] text-[var(--text-primary)] hover:opacity-85"
                }`}
              >
                <span className="w-1.5 h-1.5 rounded-full bg-[var(--green)]" />
                {peer.host_name}
              </button>
            );
          })}

          {peers.length === 0 && (
            <span className="text-[12px] text-[var(--text-tertiary)] ml-1">
              {t.displays.noPeersHint}
            </span>
          )}
        </div>

        <button
          type="button"
          onClick={onToggleLock}
          className={`inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1 text-[12px] font-medium border transition cursor-pointer ${
            cursorLocked
              ? "bg-[var(--amber-soft)] border-[var(--amber)]/40 text-[var(--amber)]"
              : "bg-[var(--bg-input)] border-transparent text-[var(--text-primary)] hover:border-[var(--border-strong)]"
          }`}
        >
          {cursorLocked ? <Lock className="w-3.5 h-3.5" /> : <Unlock className="w-3.5 h-3.5" />}
          {cursorLocked ? t.status.locked : t.status.unlocked}
        </button>
      </div>
    </div>
  );
};
