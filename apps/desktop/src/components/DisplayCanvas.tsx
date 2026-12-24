import React, { useMemo, useRef, useState } from "react";
import { Maximize2, Move, Sparkles } from "lucide-react";
import type { DisplayNode, OsKind } from "../types";
import { findCrossHostSeams, snapDisplayPosition, type SnapGuide } from "../utils/snap";

interface DisplayCanvasProps {
  localHostId: string;
  activeHostId: string;
  displays: DisplayNode[];
  hostMeta: Record<string, { name: string; os: OsKind; colorIndex: number }>;
  onCommitOrigin: (hostId: string, displayId: string, xMm: number, yMm: number) => void;
}

const HOST_PALETTES = [
  { fill: "#0c2238", stroke: "#38bdf8", badge: "#0284c7", text: "#e0f2fe", glow: "rgba(56,189,248,0.35)" },
  { fill: "#0b2a22", stroke: "#34d399", badge: "#059669", text: "#d1fae5", glow: "rgba(52,211,153,0.35)" },
  { fill: "#211638", stroke: "#a78bfa", badge: "#7c3aed", text: "#ede9fe", glow: "rgba(167,139,250,0.35)" },
  { fill: "#2c1e0c", stroke: "#fbbf24", badge: "#d97706", text: "#fef3c7", glow: "rgba(251,191,36,0.35)" },
];

export const DisplayCanvas: React.FC<DisplayCanvasProps> = ({
  localHostId,
  activeHostId,
  displays,
  hostMeta,
  onCommitOrigin,
}) => {
  const svgRef = useRef<SVGSVGElement | null>(null);
  const [draggingKey, setDraggingKey] = useState<string | null>(null);
  const [dragOffset, setDragOffset] = useState<{ dx: number; dy: number }>({ dx: 0, dy: 0 });
  const [livePositions, setLivePositions] = useState<Record<string, { x: number; y: number }>>({});
  const [guides, setGuides] = useState<SnapGuide[]>([]);
  const [zoomPad, setZoomPad] = useState<number>(130);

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
    const w = Math.max(600, maxX - minX + pad * 2);
    const h = Math.max(420, maxY - minY + pad * 2);
    return { x: minX - pad, y: minY - pad, w, h };
  }, [effectiveDisplays, zoomPad]);

  const seams = useMemo(() => findCrossHostSeams(effectiveDisplays), [effectiveDisplays]);

  const clientToMm = (clientX: number, clientY: number) => {
    const svg = svgRef.current;
    if (!svg) return { x: 0, y: 0 };
    const rect = svg.getBoundingClientRect();
    // Preserve aspect ratio mapping matching SVG `xMidYMid meet`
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
    <div className="relative flex flex-col h-full rounded-2xl border border-slate-800/90 bg-[#0c0f17] overflow-hidden shadow-2xl">
      {/* Canvas Header Bar */}
      <div className="flex items-center justify-between px-4 py-2.5 border-b border-slate-800/80 bg-slate-900/50">
        <div className="flex items-center gap-2.5">
          <Move className="w-4 h-4 text-sky-400" />
          <span className="text-xs font-semibold tracking-wide uppercase text-slate-200">
            Physical 2D Millimeter Desk Canvas
          </span>
          <span className="text-[11px] px-2 py-0.5 rounded-full bg-slate-800 text-slate-400 border border-slate-700/70">
            1:1 EDID Scale · {seams.length} active crossing {seams.length === 1 ? "seam" : "seams"}
          </span>
        </div>
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => setZoomPad((p) => (p === 130 ? 220 : 130))}
            className="inline-flex items-center gap-1.5 text-xs px-2.5 py-1 rounded-lg bg-slate-800/90 hover:bg-slate-700 text-slate-300 border border-slate-700/80 transition cursor-pointer"
          >
            <Maximize2 className="w-3.5 h-3.5" />
            {zoomPad === 130 ? "Zoom Out" : "Fit Desk"}
          </button>
        </div>
      </div>

      {/* SVG Millimeter Workspace */}
      <div className="relative flex-1 min-h-[380px]">
        <svg
          ref={svgRef}
          viewBox={`${viewBox.x} ${viewBox.y} ${viewBox.w} ${viewBox.h}`}
          preserveAspectRatio="xMidYMid meet"
          className="w-full h-full touch-none"
          onPointerMove={handlePointerMove}
          onPointerUp={handlePointerUp}
          onPointerCancel={handlePointerUp}
        >
          <defs>
            <pattern id="mm-grid" width="50" height="50" patternUnits="userSpaceOnUse">
              <circle cx="1" cy="1" r="1.4" fill="#1e293b" />
            </pattern>
            <filter id="seam-glow" x="-40%" y="-40%" width="180%" height="180%">
              <feGaussianBlur stdDeviation="4" result="blur" />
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
            fill="url(#mm-grid)"
          />

          {/* Magnetic Snap Alignment Guides */}
          {guides.map((g, idx) =>
            g.orientation === "vertical" ? (
              <line
                key={`gv-${idx}`}
                x1={g.posMm}
                y1={g.startMm}
                x2={g.posMm}
                y2={g.endMm}
                stroke="#38bdf8"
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
                stroke="#38bdf8"
                strokeWidth="2"
                strokeDasharray="6 6"
                opacity="0.8"
              />
            )
          )}

          {/* Display Tiles in True Physical Millimeters */}
          {effectiveDisplays.map((node) => {
            const key = `${node.host_id}:${node.display_id}`;
            const meta = hostMeta[node.host_id] ?? {
              name: node.host_id,
              os: "MacOS" as OsKind,
              colorIndex: 0,
            };
            const palette = HOST_PALETTES[meta.colorIndex % HOST_PALETTES.length];
            const isDragging = draggingKey === key;
            const isActiveHost = node.host_id === activeHostId;
            const isLocal = node.host_id === localHostId;
            const { x, y } = node.canvas_origin_mm;
            const { width_mm: w, height_mm: h } = node.physical_mm;
            const localBadge =
              meta.os === "Windows" ? "(This PC)" : meta.os === "MacOS" ? "(This Mac)" : "(Local)";

            return (
              <g
                key={key}
                transform={`translate(${x}, ${y})`}
                onPointerDown={(e) => handlePointerDown(e, node)}
                className={isDragging ? "cursor-grabbing" : "cursor-grab"}
              >
                {/* Active focus aura */}
                {isActiveHost && (
                  <rect
                    x={-5}
                    y={-5}
                    width={w + 10}
                    height={h + 10}
                    rx={14}
                    fill="none"
                    stroke={palette.stroke}
                    strokeWidth={3}
                    opacity={0.45}
                  />
                )}

                {/* Display bezel */}
                <rect
                  x={0}
                  y={0}
                  width={w}
                  height={h}
                  rx={10}
                  fill={palette.fill}
                  stroke={isDragging ? "#ffffff" : palette.stroke}
                  strokeWidth={isDragging ? 4 : 2.5}
                />

                {/* Top pill: Host Name & OS */}
                <rect
                  x={14}
                  y={14}
                  width={Math.min(w - 28, 220)}
                  height={28}
                  rx={7}
                  fill={palette.badge}
                  opacity={0.92}
                />
                <text
                  x={24}
                  y={33}
                  fill="#ffffff"
                  fontSize="14"
                  fontWeight="700"
                >
                  {meta.name} {isLocal ? localBadge : `· ${meta.os}`}
                </text>

                {/* Center Display Label */}
                <text
                  x={w / 2}
                  y={h / 2 - 4}
                  textAnchor="middle"
                  fill={palette.text}
                  fontSize={w < 320 ? "16" : "20"}
                  fontWeight="700"
                >
                  {node.name}
                </text>
                <text
                  x={w / 2}
                  y={h / 2 + 22}
                  textAnchor="middle"
                  fill="#94a3b8"
                  fontSize="13"
                  fontFamily="ui-monospace, SFMono-Regular, monospace"
                >
                  {node.logical_rect.width}×{node.logical_rect.height} @{node.dpi_scale.toFixed(1)}x
                </text>
                <text
                  x={w / 2}
                  y={h / 2 + 42}
                  textAnchor="middle"
                  fill="#64748b"
                  fontSize="12"
                  fontFamily="ui-monospace, SFMono-Regular, monospace"
                >
                  {Math.round(w)} × {Math.round(h)} mm
                </text>

                {/* Origin coordinate stamp */}
                <text
                  x={14}
                  y={h - 14}
                  fill="#64748b"
                  fontSize="11"
                  fontFamily="ui-monospace, SFMono-Regular, monospace"
                >
                  ({Math.round(x)}, {Math.round(y)}) mm
                </text>
              </g>
            );
          })}

          {/* Glowing Cross-Host Active Crossing Seams */}
          {seams.map((s) => (
            <line
              key={s.id}
              x1={s.x1}
              y1={s.y1}
              x2={s.x2}
              y2={s.y2}
              stroke="#22d3ee"
              strokeWidth="6"
              strokeLinecap="round"
              filter="url(#seam-glow)"
              opacity="0.92"
            />
          ))}
        </svg>

        {/* Bottom Canvas Hint & Millimeter Scale Legend */}
        <div className="pointer-events-none absolute bottom-3 left-4 right-4 flex items-center justify-between text-[11px] text-slate-400">
          <div className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg bg-slate-900/85 border border-slate-800 backdrop-blur">
            <Sparkles className="w-3.5 h-3.5 text-cyan-400" />
            Drag any monitor to reposition · Snaps to 0.0 mm seams · Hot-reloads daemon live
          </div>
          <div className="px-2.5 py-1 rounded-lg bg-slate-900/85 border border-slate-800 font-mono text-cyan-300">
            Grid = 50 mm
          </div>
        </div>
      </div>
    </div>
  );
};
