import React from "react";
import { AlertTriangle, CheckCircle2, Hand, Lock, Shield, Sliders, Unlock } from "lucide-react";
import type { DaemonStatusSnapshot, GestureMode } from "../types";

interface SettingsPanelProps {
  snapshot: DaemonStatusSnapshot;
  onToggleLock: () => void;
  onEdgePushChange: (px: number) => void;
  onGestureModeChange: (mode: GestureMode) => void;
}

const GESTURE_OPTIONS: Array<{ value: GestureMode; label: string; hint: string }> = [
  { value: "off", label: "Off", hint: "2-finger scroll only" },
  { value: "multitouch", label: "Multitouch", hint: "3-finger Spaces & Pinch" },
  { value: "multitouch-dock", label: "Dock Swipe", hint: "Continuous animation" },
];

export const SettingsPanel: React.FC<SettingsPanelProps> = ({
  snapshot,
  onToggleLock,
  onEdgePushChange,
  onGestureModeChange,
}) => {
  const inputMonOk = snapshot.input_monitoring_trusted ?? true;
  const captureOk = snapshot.capture_active ?? true;
  const permissionOk = snapshot.accessibility_trusted && inputMonOk && captureOk;

  return (
    <div className="flex flex-col gap-3.5 rounded-2xl border border-slate-800/90 bg-[#0c0f17] p-4 shadow-xl">
      <div className="flex items-center gap-2">
        <Sliders className="w-4 h-4 text-sky-400" />
        <h2 className="text-xs font-semibold uppercase tracking-wide text-slate-200">
          Ergonomics & Safety
        </h2>
      </div>

      {/* OS Accessibility & Input Monitoring Permission Status */}
      <div
        className={`flex items-center justify-between rounded-xl border px-3 py-2 text-xs ${
          permissionOk
            ? "border-emerald-500/30 bg-emerald-500/5 text-emerald-300"
            : "border-amber-500/40 bg-amber-500/10 text-amber-200"
        }`}
      >
        <div className="flex items-center gap-2">
          {permissionOk ? (
            <CheckCircle2 className="w-4 h-4 text-emerald-400 shrink-0" />
          ) : (
            <AlertTriangle className="w-4 h-4 text-amber-400 shrink-0" />
          )}
          <span>Input Capture Permission</span>
        </div>
        <span className="font-mono font-semibold">
          {permissionOk
            ? "ACTIVE"
            : !snapshot.accessibility_trusted
              ? "NO ACCESSIBILITY"
              : !inputMonOk
                ? "NO INPUT MONITOR"
                : "CAPTURE INACTIVE"}
        </span>
      </div>

      {/* Cursor Lock Toggle */}
      <button
        type="button"
        onClick={onToggleLock}
        className={`flex items-center justify-between rounded-xl border px-3 py-2.5 text-xs font-medium transition cursor-pointer ${
          snapshot.cursor_locked
            ? "border-amber-400/60 bg-amber-500/15 text-amber-200"
            : "border-slate-800 bg-slate-900/60 hover:border-slate-700 text-slate-200"
        }`}
      >
        <span className="inline-flex items-center gap-2">
          {snapshot.cursor_locked ? (
            <Lock className="w-4 h-4 text-amber-400" />
          ) : (
            <Unlock className="w-4 h-4 text-slate-400" />
          )}
          Cursor Lock (Pause Edge Crossing)
        </span>
        <span className="font-mono text-[11px] px-2 py-0.5 rounded bg-slate-950/70">
          {snapshot.cursor_locked ? "LOCKED" : "ACTIVE"}
        </span>
      </button>

      {/* Edge Push Resistance Slider */}
      <div className="space-y-1.5">
        <div className="flex items-center justify-between text-xs">
          <span className="text-slate-300">Seam Push Resistance</span>
          <span className="font-mono text-sky-300">{Math.round(snapshot.edge_push_px)} px</span>
        </div>
        <input
          type="range"
          min={0}
          max={30}
          step={1}
          value={Math.round(snapshot.edge_push_px)}
          onChange={(e) => onEdgePushChange(Number(e.target.value))}
          className="w-full accent-sky-400 cursor-pointer"
        />
        <div className="flex justify-between text-[10px] text-slate-500">
          <span>0 px (Instant)</span>
          <span>6 px (Balanced)</span>
          <span>30 px (Firm)</span>
        </div>
      </div>

      {/* Trackpad Gesture Mode Selector */}
      <div className="space-y-1.5">
        <div className="flex items-center gap-1.5 text-xs text-slate-300">
          <Hand className="w-3.5 h-3.5 text-slate-400" />
          <span>Trackpad Gestures</span>
        </div>
        <div className="grid grid-cols-3 gap-1.5">
          {GESTURE_OPTIONS.map((opt) => {
            const active = snapshot.gesture_mode === opt.value;
            return (
              <button
                key={opt.value}
                type="button"
                title={opt.hint}
                onClick={() => onGestureModeChange(opt.value)}
                className={`rounded-lg px-2 py-1.5 text-[11px] font-medium border transition cursor-pointer ${
                  active
                    ? "bg-sky-500/20 border-sky-400/70 text-sky-200"
                    : "bg-slate-900/70 border-slate-800 text-slate-400 hover:text-slate-200"
                }`}
              >
                {opt.label}
              </button>
            );
          })}
        </div>
      </div>

      {/* Emergency Escape & Hotkeys Reference */}
      <div className="rounded-xl border border-slate-800/80 bg-slate-950/60 p-2.5 text-[11px] text-slate-400 space-y-1">
        <div className="flex items-center gap-1.5 text-slate-300 font-medium mb-1">
          <Shield className="w-3.5 h-3.5 text-cyan-400" />
          Hardware-Level Safety Hotkeys
        </div>
        <div className="flex justify-between">
          <span>Cycle Host Focus</span>
          <kbd className="font-mono text-slate-200">Ctrl+Opt+Tab</kbd>
        </div>
        <div className="flex justify-between">
          <span>Toggle Cursor Lock</span>
          <kbd className="font-mono text-slate-200">Ctrl+Opt+L</kbd>
        </div>
        <div className="flex justify-between">
          <span>Emergency Recall</span>
          <kbd className="font-mono text-rose-300">Ctrl+Opt+Esc / 3×Esc</kbd>
        </div>
      </div>
    </div>
  );
};
