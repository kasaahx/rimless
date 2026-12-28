import React, { useMemo, useRef, useState } from "react";
import {
  ArrowRight,
  Check,
  CheckCircle2,
  Copy,
  Lock,
  Maximize2,
  Monitor,
  RotateCcw,
  Sparkles,
  Unlock,
} from "lucide-react";
import { COPY, type Locale } from "../i18n";
import type { DisplayNode, OsKind, RemotePeerSummary } from "../types";
import { findCrossHostSeams, snapDisplayPosition, type SnapGuide } from "../utils/snap";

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

const WALLPAPER_GRADIENTS = [
  { id: "wp-0", start: "#2563eb", end: "#4f46e5", accent: "#60a5fa" }, // Apple Blue-Indigo (Local)
  { id: "wp-1", start: "#0d9488", end: "#059669", accent: "#34d399" }, // Teal-Emerald (Peer 1)
  { id: "wp-2", start: "#7c3aed", end: "#6366f1", accent: "#a78bfa" }, // Violet (Peer 2)
  { id: "wp-3", start: "#d97706", end: "#e11d48", accent: "#fbbf24" }, // Sunset (Peer 3)
];

function formatPairCode(code: string): string {
  const digits = code.replace(/\s+/g, "");
  if (digits.length === 6) {
    return `${digits.slice(0, 3)} ${digits.slice(3)}`;
  }
  return code || "------";
}

export const DisplayCanvas: React.FC<DisplayCanvasProps> = ({
  locale,
  localHostId,
  localHostName,
  localOs,
  pairCode,
  daemonOnline,
  permissionsOk,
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
      window.setTimeout(() => setCopiedCode(false), 1800);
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

  const step1Ready = daemonOnline && permissionsOk;

  return (
    <div className="flex flex-col h-full gap-4">
      {/* Header Row */}
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <h1 className="text-[22px] font-semibold tracking-tight text-[var(--text-primary)]">
            {t.displays.title}
          </h1>
          <p className="text-[13px] text-[var(--text-secondary)] mt-0.5">
            {t.displays.subtitle}
          </p>
        </div>

        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={onResetLayout}
            className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-card-subtle)] px-3 py-1.5 text-[12px] font-medium text-[var(--text-primary)] transition cursor-pointer"
            style={{ boxShadow: "var(--shadow-card)" }}
          >
            <RotateCcw className="w-3.5 h-3.5 text-[var(--text-secondary)]" />
            {t.displays.resetBtn}
          </button>
          <button
            type="button"
            onClick={() => setZoomPad((p) => (p === 125 ? 220 : 125))}
            className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-card-subtle)] px-3 py-1.5 text-[12px] font-medium text-[var(--text-primary)] transition cursor-pointer"
            style={{ boxShadow: "var(--shadow-card)" }}
          >
            <Maximize2 className="w-3.5 h-3.5 text-[var(--text-secondary)]" />
            {zoomPad === 125 ? t.displays.zoomOutBtn : t.displays.fitBtn}
          </button>
        </div>
      </div>

      {/* First-Time 3-Step Quick Start Card (automatically hidden once connected) */}
      {peers.length === 0 && (
        <div
          className="rounded-2xl border border-[var(--accent)]/25 bg-[var(--bg-card)] p-4 space-y-3"
          style={{ boxShadow: "var(--shadow-card)" }}
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2 text-[13.5px] font-semibold text-[var(--text-primary)]">
              <Sparkles className="w-4 h-4 text-[var(--accent)]" />
              {t.displays.onboardingTitle}
            </div>
            <button
              type="button"
              onClick={onGoToDevices}
              className="inline-flex items-center gap-1 text-[12px] font-medium text-[var(--accent)] hover:underline cursor-pointer"
            >
              {t.displays.onboardingManualLink}
              <ArrowRight className="w-3.5 h-3.5" />
            </button>
          </div>

          <div className="grid grid-cols-1 md:grid-cols-3 gap-3">
            {/* Step 1 */}
            <div className="rounded-xl bg-[var(--bg-card-subtle)] border border-[var(--border-hairline)] p-3 space-y-1">
              <div className="flex items-center gap-1.5 text-[12.5px] font-semibold text-[var(--text-primary)]">
                {step1Ready && <CheckCircle2 className="w-3.5 h-3.5 text-[var(--green)] shrink-0" />}
                <span>{t.displays.onboardingStep1Title}</span>
              </div>
              <p
                className={`text-[12px] leading-relaxed ${
                  step1Ready ? "text-[var(--green)]" : "text-[var(--amber)]"
                }`}
              >
                {step1Ready
                  ? t.displays.onboardingStep1Ok
                  : !daemonOnline
                  ? t.displays.onboardingStep1NeedStart
                  : t.displays.onboardingStep1NeedPerm}
              </p>
            </div>

            {/* Step 2: Live Pair Code with 1-click copy */}
            <div className="rounded-xl bg-[var(--bg-card-subtle)] border border-[var(--border-hairline)] p-3 space-y-1.5">
              <div className="text-[12.5px] font-semibold text-[var(--text-primary)]">
                {t.displays.onboardingStep2Title}
              </div>
              <p className="text-[11.5px] text-[var(--text-secondary)] leading-relaxed">
                {t.displays.onboardingStep2Desc}
              </p>
              <div className="flex items-center gap-2 pt-0.5">
                <span className="font-mono text-[15px] font-semibold tracking-widest px-2.5 py-0.5 rounded-lg bg-[var(--bg-card)] border border-[var(--border-hairline)] text-[var(--text-primary)]">
                  {formatPairCode(pairCode) || "—"}
                </span>
                <button
                  type="button"
                  disabled={!pairCode}
                  onClick={handleCopyCode}
                  className="inline-flex items-center gap-1 rounded-lg bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[11.5px] font-medium px-2.5 py-1 transition cursor-pointer"
                >
                  {copiedCode ? <Check className="w-3 h-3" /> : <Copy className="w-3 h-3" />}
                  {copiedCode ? t.devices.copied : t.devices.copy}
                </button>
              </div>
            </div>

            {/* Step 3 */}
            <div className="rounded-xl bg-[var(--bg-card-subtle)] border border-[var(--border-hairline)] p-3 space-y-1">
              <div className="text-[12.5px] font-semibold text-[var(--text-primary)]">
                {t.displays.onboardingStep3Title}
              </div>
              <p className="text-[11.5px] text-[var(--text-secondary)] leading-relaxed">
                {t.displays.onboardingStep3Desc}
              </p>
            </div>
          </div>
        </div>
      )}

      {/* Main Apple-style Interactive Display Stage */}
      <div
        className="relative flex-1 min-h-[320px] rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-canvas)] overflow-hidden flex flex-col"
        style={{ boxShadow: "var(--shadow-card)" }}
      >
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
            <pattern id="apple-mm-grid" width="48" height="48" patternUnits="userSpaceOnUse">
              <circle cx="2" cy="2" r="1.4" fill="var(--grid-dot)" />
            </pattern>
            {WALLPAPER_GRADIENTS.map((g) => (
              <linearGradient key={g.id} id={g.id} x1="0%" y1="0%" x2="100%" y2="100%">
                <stop offset="0%" stopColor={g.start} />
                <stop offset="100%" stopColor={g.end} />
              </linearGradient>
            ))}
            <filter id="tile-shadow" x="-15%" y="-15%" width="130%" height="140%">
              <feDropShadow dx="0" dy="8" stdDeviation="10" floodColor="#000000" floodOpacity="0.22" />
            </filter>
            <filter id="seam-soft-glow" x="-40%" y="-40%" width="180%" height="180%">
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
            fill="url(#apple-mm-grid)"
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
                stroke="var(--accent)"
                strokeWidth="2"
                strokeDasharray="6 6"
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
                strokeWidth="2"
                strokeDasharray="6 6"
                opacity="0.75"
              />
            )
          )}

          {/* Display Tiles */}
          {effectiveDisplays.map((node) => {
            const key = `${node.host_id}:${node.display_id}`;
            const meta = hostMeta[node.host_id] ?? {
              name: node.host_id,
              os: "MacOS" as OsKind,
              colorIndex: 0,
            };
            const wp = WALLPAPER_GRADIENTS[meta.colorIndex % WALLPAPER_GRADIENTS.length];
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
                className={node.online === false ? "cursor-default" : isDragging ? "cursor-grabbing" : "cursor-grab"}
                filter="url(#tile-shadow)"
                opacity={node.online === false ? 0.45 : 1}
              >
                {isActiveHost && (
                  <rect
                    x={-6}
                    y={-6}
                    width={w + 12}
                    height={h + 12}
                    rx={18}
                    fill="none"
                    stroke="var(--accent)"
                    strokeWidth={4}
                    opacity={0.85}
                  />
                )}

                <rect
                  x={0}
                  y={0}
                  width={w}
                  height={h}
                  rx={14}
                  fill={`url(#${wp.id})`}
                  stroke={isDragging ? "#ffffff" : "rgba(255,255,255,0.28)"}
                  strokeWidth={isDragging ? 3.5 : 2}
                />

                {isMac ? (
                  <>
                    <rect
                      x={2}
                      y={2}
                      width={w - 4}
                      height={16}
                      rx={10}
                      fill="rgba(255,255,255,0.16)"
                    />
                    {w < 400 && (
                      <rect
                        x={w / 2 - 22}
                        y={2}
                        width={44}
                        height={10}
                        rx={4}
                        fill="rgba(0,0,0,0.45)"
                      />
                    )}
                  </>
                ) : (
                  <rect
                    x={2}
                    y={h - 18}
                    width={w - 4}
                    height={16}
                    rx={8}
                    fill="rgba(0,0,0,0.24)"
                  />
                )}

                <rect
                  x={16}
                  y={26}
                  width={Math.min(w - 32, Math.max(120, meta.name.length * 11 + 64))}
                  height={28}
                  rx={14}
                  fill="rgba(0,0,0,0.28)"
                />
                <text x={30} y={45} fill="#ffffff" fontSize="14" fontWeight="600">
                  {meta.name}{" "}
                  {isLocal ? `· ${localTag}` : `· ${meta.os === "MacOS" ? "macOS" : meta.os}`}
                </text>

                <text
                  x={w / 2}
                  y={h / 2 + 2}
                  textAnchor="middle"
                  fill="#ffffff"
                  fontSize={w < 360 ? "18" : "24"}
                  fontWeight="600"
                >
                  {node.name}
                </text>
                <text
                  x={w / 2}
                  y={h / 2 + 28}
                  textAnchor="middle"
                  fill="rgba(255,255,255,0.78)"
                  fontSize="13"
                  fontWeight="500"
                >
                  {node.online === false
                    ? locale === "zh"
                      ? "离线 · 已记住位置"
                      : "Offline · position remembered"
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
              stroke="#38bdf8"
              strokeWidth="6"
              strokeLinecap="round"
              filter="url(#seam-soft-glow)"
              opacity="0.95"
            />
          ))}
        </svg>

        <div className="px-4 py-2.5 border-t border-[var(--border-hairline)] bg-[var(--bg-card)] flex flex-wrap items-center justify-between gap-2 text-[12px] text-[var(--text-secondary)]">
          <div className="flex items-center gap-2">
            <span className="inline-block w-2 h-2 rounded-full bg-[#38bdf8]" />
            <span>{layoutRestored ? t.devices.layoutRestoredHint : t.displays.dragHint}</span>
          </div>
          <span className="font-medium text-[var(--text-primary)]">
            {t.displays.seamsCount(seams.length)}
          </span>
        </div>
      </div>

      {/* Quick Control Strip Under Canvas */}
      <div
        className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] px-4 py-3 flex flex-wrap items-center justify-between gap-3"
        style={{ boxShadow: "var(--shadow-card)" }}
      >
        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={() => onSwitchHost(localHostId)}
            className={`inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-[12px] font-medium transition cursor-pointer ${
              activeHostId === localHostId
                ? "bg-[var(--accent)] text-white"
                : "bg-[var(--bg-input)] text-[var(--text-primary)] hover:opacity-85"
            }`}
          >
            <Monitor className="w-3.5 h-3.5" />
            {localHostName}
            <span className="opacity-75">
              ({localOs === "Windows" ? t.status.thisPc : t.status.thisMac})
            </span>
          </button>

          {peers.map((peer) => {
            const active = activeHostId === peer.host_id;
            return (
              <button
                key={peer.host_id}
                type="button"
                onClick={() => onSwitchHost(peer.host_id)}
                className={`inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-[12px] font-medium transition cursor-pointer ${
                  active
                    ? "bg-[var(--accent)] text-white"
                    : "bg-[var(--bg-input)] text-[var(--text-primary)] hover:opacity-85"
                }`}
              >
                <span className="w-1.5 h-1.5 rounded-full bg-emerald-400" />
                {peer.host_name}
              </button>
            );
          })}

          {peers.length === 0 && (
            <button
              type="button"
              onClick={onGoToDevices}
              className="inline-flex items-center gap-1.5 text-[12px] text-[var(--accent)] hover:underline cursor-pointer ml-1"
            >
              <span>{t.displays.noPeersHint}</span>
              <span className="font-medium inline-flex items-center gap-0.5">
                {t.displays.goToDevices}
                <ArrowRight className="w-3.5 h-3.5" />
              </span>
            </button>
          )}
        </div>

        <button
          type="button"
          onClick={onToggleLock}
          className={`inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-[12px] font-medium border transition cursor-pointer ${
            cursorLocked
              ? "bg-[var(--amber-soft)] border-[var(--amber)] text-[var(--amber)]"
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
