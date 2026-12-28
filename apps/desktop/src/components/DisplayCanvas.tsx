import React, { useMemo, useRef, useState } from "react";
import {
  ArrowRight,
  Check,
  Copy,
  Lock,
  Maximize2,
  Monitor,
  RotateCcw,
  Unlock,
} from "lucide-react";
import { COPY, type Locale } from "../i18n";
import type { DisplayNode, OsKind, RemotePeerSummary } from "../types";
import { findCrossHostSeams, snapDisplayPosition, type SnapGuide } from "../utils/snap";
import { PageHeader } from "./AppleControls";

interface DisplayCanvasProps {
  locale: Locale;
  localHostId: string;
  localHostName: string;
  localOs: OsKind;
  pairCode: string;
  daemonOnline: boolean;
  permissionsOk: boolean;
  activeHostId: string;
  cursorLocked: boolean;
  peers: RemotePeerSummary[];
  displays: DisplayNode[];
  layoutRestored?: boolean;
  hostMeta: Record<string, { name: string; os: OsKind; colorIndex: number }>;
  onCommitOrigin: (hostId: string, displayId: string, xMm: number, yMm: number) => void;
  onResetLayout: () => void;
  onSwitchHost: (targetHostId?: string | null) => void;
  onToggleLock: () => void;
  onGoToDevices: () => void;
}

const HOST_PALETTE = [
  { dot: "#0071e3", tint: "rgba(0, 113, 227, 0.08)" },
  { dot: "#10b981", tint: "rgba(16, 185, 129, 0.09)" },
  { dot: "#8b5cf6", tint: "rgba(139, 92, 246, 0.09)" },
  { dot: "#f59e0b", tint: "rgba(245, 158, 11, 0.10)" },
];

function formatPairCode(code: string): string {
  const digits = code.replace(/\s+/g, "");
  if (digits.length === 6) return `${digits.slice(0, 3)} ${digits.slice(3)}`;
  return code || "------";
}

export const DisplayCanvas: React.FC<DisplayCanvasProps> = ({
  locale,
  localHostId,
  localHostName,
  localOs,
  pairCode,
  activeHostId,
  cursorLocked,
  peers,
  displays,
  layoutRestored = false,
  hostMeta,
  onCommitOrigin,
  onResetLayout,
  onSwitchHost,
  onToggleLock,
  onGoToDevices,
}) => {
  const t = COPY[locale];
  const svgRef = useRef<SVGSVGElement | null>(null);
  const [draggingKey, setDraggingKey] = useState<string | null>(null);
  const [dragOffset, setDragOffset] = useState<{ dx: number; dy: number }>({ dx: 0, dy: 0 });
  const [livePositions, setLivePositions] = useState<Record<string, { x: number; y: number }>>({});
  const [guides, setGuides] = useState<SnapGuide[]>([]);
  const [zoomPad, setZoomPad] = useState<number>(125);
  const [copiedCode, setCopiedCode] = useState(false);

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
      const key = `${d.host_id}:${d.display_id}`;
      const live = livePositions[key];
      if (!live) return d;
      return { ...d, canvas_origin_mm: live };
    });
  }, [displays, livePositions]);

  const viewBox = useMemo(() => {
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

  const seams = useMemo(() => findCrossHostSeams(effectiveDisplays), [effectiveDisplays]);

  const clientToMm = (clientX: number, clientY: number) => {
    const svg = svgRef.current;
    if (!svg) return { x: 0, y: 0 };
    const rect = svg.getBoundingClientRect();
    const scale = Math.min(rect.width / viewBox.w, rect.height / viewBox.h);
    const renderedW = viewBox.w * scale;
    const renderedH = viewBox.h * scale;
    const offsetX = rect.left + (rect.width - renderedW) / 2;
    const offsetY = rect.top + (rect.height - renderedH) / 2;
    return {
      x: viewBox.x + (clientX - offsetX) / scale,
      y: viewBox.y + (clientY - offsetY) / scale,
    };
  };

  const handlePointerDown = (e: React.PointerEvent, node: DisplayNode) => {
    if (node.online === false) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    const pt = clientToMm(e.clientX, e.clientY);
    const key = `${node.host_id}:${node.display_id}`;
    setDraggingKey(key);
    setDragOffset({
      dx: pt.x - node.canvas_origin_mm.x,
      dy: pt.y - node.canvas_origin_mm.y,
    });
  };

  const handlePointerMove = (e: React.PointerEvent) => {
    if (!draggingKey) return;
    const node = effectiveDisplays.find((d) => `${d.host_id}:${d.display_id}` === draggingKey);
    if (!node) return;
    const pt = clientToMm(e.clientX, e.clientY);
    const proposedX = pt.x - dragOffset.dx;
    const proposedY = pt.y - dragOffset.dy;
    const others = effectiveDisplays.filter((d) => `${d.host_id}:${d.display_id}` !== draggingKey);
    const snapped = snapDisplayPosition(node, proposedX, proposedY, others);
    setLivePositions((prev) => ({
      ...prev,
      [draggingKey]: { x: snapped.x, y: snapped.y },
    }));
    setGuides(snapped.guides);
  };

  const handlePointerUp = () => {
    if (!draggingKey) return;
    const pos = livePositions[draggingKey];
    const sepIdx = draggingKey.indexOf(":");
    const hostId = draggingKey.slice(0, sepIdx);
    const displayId = draggingKey.slice(sepIdx + 1);
    setDraggingKey(null);
    setGuides([]);
    if (pos) {
      onCommitOrigin(hostId, displayId, pos.x, pos.y);
      setLivePositions((prev) => {
        const next = { ...prev };
        delete next[draggingKey];
        return next;
      });
    }
  };

  return (
    <div className="flex flex-col h-full gap-3.5">
      <PageHeader
        title={t.displays.title}
        subtitle={t.displays.subtitle}
        right={
          <>
            <button
              type="button"
              onClick={onResetLayout}
              className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] px-2.5 py-1.5 text-[12px] font-medium text-[var(--text-primary)] transition cursor-pointer"
            >
              <RotateCcw className="w-3.5 h-3.5 text-[var(--text-secondary)]" />
              {t.displays.resetBtn}
            </button>
            <button
              type="button"
              onClick={() => setZoomPad((p) => (p === 125 ? 220 : 125))}
              className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] px-2.5 py-1.5 text-[12px] font-medium text-[var(--text-primary)] transition cursor-pointer"
            >
              <Maximize2 className="w-3.5 h-3.5 text-[var(--text-secondary)]" />
              {zoomPad === 125 ? t.displays.zoomOutBtn : t.displays.fitBtn}
            </button>
          </>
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

      {/* Adaptive Light/Dark Frosted Display Stage */}
      <div className="relative flex-1 min-h-[340px] rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] overflow-hidden flex flex-col">
        <svg
          ref={svgRef}
          viewBox={`${viewBox.x} ${viewBox.y} ${viewBox.w} ${viewBox.h}`}
          preserveAspectRatio="xMidYMid meet"
          className="w-full flex-1 touch-none"
          onPointerMove={handlePointerMove}
          onPointerUp={handlePointerUp}
          onPointerCancel={handlePointerUp}
        >
          <defs>
            <pattern id="mm-dot-grid" width="44" height="44" patternUnits="userSpaceOnUse">
              <circle cx="1.5" cy="1.5" r="1.2" fill="var(--grid-dot)" />
            </pattern>
            <linearGradient id="adaptive-panel" x1="0%" y1="0%" x2="0%" y2="100%">
              <stop offset="0%" stopColor="var(--tile-bg-top)" />
              <stop offset="100%" stopColor="var(--tile-bg-bottom)" />
            </linearGradient>
            <filter id="tile-elev" x="-12%" y="-12%" width="124%" height="130%">
              <feDropShadow dx="0" dy="6" stdDeviation="8" floodColor="#0f172a" floodOpacity="0.12" />
            </filter>
            <filter id="seam-glow" x="-40%" y="-40%" width="180%" height="180%">
              <feGaussianBlur stdDeviation="3.5" result="blur" />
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
                strokeWidth="1.8"
                strokeDasharray="5 5"
                opacity="0.75"
              />
            ) : (
              <line
                key={`gh-${idx}`}
                x1={g.startMm}
                y1={g.posMm}
                x2={g.endMm}
                y2={g.posMm}
                stroke="var(--accent)"
                strokeWidth="1.8"
                strokeDasharray="5 5"
                opacity="0.75"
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
            const palette = HOST_PALETTE[meta.colorIndex % HOST_PALETTE.length];
            const isDragging = draggingKey === key;
            const isActiveHost = node.host_id === activeHostId;
            const isLocal = node.host_id === localHostId;
            const { x, y } = node.canvas_origin_mm;
            const { width_mm: w, height_mm: h } = node.physical_mm;
            const localTag = localOs === "Windows" ? t.status.thisPc : t.status.thisMac;
            const isMac = meta.os === "MacOS";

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
                opacity={node.online === false ? 0.48 : 1}
              >
                {isActiveHost && (
                  <rect
                    x={-5}
                    y={-5}
                    width={w + 10}
                    height={h + 10}
                    rx={17}
                    fill="none"
                    stroke={palette.dot}
                    strokeWidth={3}
                    opacity={0.85}
                  />
                )}

                {/* Main adaptive frosted panel */}
                <rect
                  x={0}
                  y={0}
                  width={w}
                  height={h}
                  rx={12}
                  fill="url(#adaptive-panel)"
                  stroke={isDragging ? palette.dot : "var(--tile-border)"}
                  strokeWidth={isDragging ? 2.5 : 1.5}
                />

                {/* Soft host identity tint wash */}
                <rect
                  x={1}
                  y={1}
                  width={w - 2}
                  height={h - 2}
                  rx={11}
                  fill={palette.tint}
                />

                {/* Top accent bar (macOS menu bar / Windows taskbar cue) */}
                {isMac ? (
                  <rect
                    x={2}
                    y={2}
                    width={w - 4}
                    height={14}
                    rx={9}
                    fill="var(--tile-bar)"
                  />
                ) : (
                  <rect
                    x={2}
                    y={h - 16}
                    width={w - 4}
                    height={14}
                    rx={8}
                    fill="var(--tile-bar)"
                  />
                )}

                {/* Host badge */}
                <circle cx={22} cy={35} r={4.5} fill={palette.dot} />
                <text x={34} y={40} fill="var(--tile-text)" fontSize="13.5" fontWeight="600">
                  {meta.name}
                  {isLocal ? ` · ${localTag}` : ""}
                </text>

                <text
                  x={w / 2}
                  y={h / 2 + 4}
                  textAnchor="middle"
                  fill="var(--tile-text)"
                  fontSize={w < 360 ? "17" : "22"}
                  fontWeight="600"
                >
                  {node.name}
                </text>
                <text
                  x={w / 2}
                  y={h / 2 + 28}
                  textAnchor="middle"
                  fill="var(--tile-subtext)"
                  fontSize="12.5"
                  fontWeight="500"
                >
                  {node.online === false
                    ? locale === "zh"
                      ? "离线"
                      : "Offline"
                    : `${node.logical_rect.width} × ${node.logical_rect.height}`}
                </text>
              </g>
            );
          })}

          {seams.map((s) => (
            <line
              key={s.id}
              x1={s.x1}
              y1={s.y1}
              x2={s.x2}
              y2={s.y2}
              stroke="#0ea5e9"
              strokeWidth="5"
              strokeLinecap="round"
              filter="url(#seam-glow)"
              opacity="0.95"
            />
          ))}
        </svg>

        <div className="px-4 py-2 border-t border-[var(--border-hairline)] bg-[var(--bg-card)] flex flex-wrap items-center justify-between gap-2 text-[11.5px] text-[var(--text-secondary)]">
          <div className="flex items-center gap-2">
            <span className="inline-block w-1.5 h-1.5 rounded-full bg-[#0ea5e9]" />
            <span>{layoutRestored ? t.displays.layoutRestoredHint : t.displays.dragHint}</span>
          </div>
          <span className="font-medium text-[var(--text-primary)]">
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
            return (
              <button
                key={peer.host_id}
                type="button"
                onClick={() => onSwitchHost(peer.host_id)}
                className={`inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1 text-[12px] font-medium transition cursor-pointer ${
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
