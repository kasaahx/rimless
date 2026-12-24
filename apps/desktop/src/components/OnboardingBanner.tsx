import React, { useState } from "react";
import {
  CheckCircle2,
  KeyRound,
  Power,
  Rocket,
  ShieldAlert,
  Trash2,
  X,
} from "lucide-react";

interface OnboardingBannerProps {
  daemonOnline: boolean;
  accessibilityTrusted: boolean;
  inTauri: boolean;
  onStartDaemon: (pairCode: string) => void;
  onRequestAccessibility: () => void;
  onInstallAutostart: (pairCode: string) => void;
  onUninstallAutostart: () => void;
  onDismiss: () => void;
}

export const OnboardingBanner: React.FC<OnboardingBannerProps> = ({
  daemonOnline,
  accessibilityTrusted,
  inTauri,
  onStartDaemon,
  onRequestAccessibility,
  onInstallAutostart,
  onUninstallAutostart,
  onDismiss,
}) => {
  const [pairCode, setPairCode] = useState("123456");

  return (
    <div className="rounded-2xl border border-sky-500/35 bg-gradient-to-r from-sky-950/40 via-slate-900/80 to-emerald-950/30 p-3.5 shadow-xl">
      <div className="flex items-start justify-between gap-3">
        <div className="flex items-center gap-2">
          <Rocket className="w-4 h-4 text-sky-400 shrink-0" />
          <span className="text-xs font-semibold uppercase tracking-wide text-sky-200">
            Quick Setup & Auto-Start
          </span>
          {!inTauri && (
            <span className="text-[11px] text-slate-400">
              (Actions invoke native OS setup when running inside Rimless Desktop)
            </span>
          )}
        </div>
        <button
          type="button"
          onClick={onDismiss}
          className="text-slate-400 hover:text-slate-200 p-0.5 rounded cursor-pointer"
          title="Hide setup bar"
        >
          <X className="w-4 h-4" />
        </button>
      </div>

      <div className="mt-3 grid grid-cols-1 md:grid-cols-3 gap-2.5 text-xs">
        {/* Step 1: Shared Desk Pair Code & Daemon */}
        <div className="rounded-xl border border-slate-800/90 bg-slate-950/60 p-2.5 flex flex-col justify-between gap-2">
          <div className="flex items-center justify-between">
            <span className="inline-flex items-center gap-1.5 font-medium text-slate-200">
              <KeyRound className="w-3.5 h-3.5 text-sky-400" />
              1. Mesh Daemon & Pair Code
            </span>
            {daemonOnline ? (
              <CheckCircle2 className="w-4 h-4 text-emerald-400" />
            ) : (
              <ShieldAlert className="w-4 h-4 text-amber-400" />
            )}
          </div>
          <div className="flex items-center gap-2">
            <input
              type="text"
              value={pairCode}
              onChange={(e) => setPairCode(e.target.value)}
              placeholder="123456"
              className="w-24 rounded-lg bg-slate-900 border border-slate-700 px-2 py-1 font-mono text-xs text-slate-100 focus:outline-none focus:border-sky-400"
            />
            <button
              type="button"
              onClick={() => onStartDaemon(pairCode)}
              className="flex-1 rounded-lg bg-sky-500/20 hover:bg-sky-500/30 border border-sky-400/50 text-sky-200 font-medium py-1 px-2 transition cursor-pointer"
            >
              {daemonOnline ? "Apply Code" : "Start Daemon"}
            </button>
          </div>
        </div>

        {/* Step 2: OS Input Permission */}
        <div className="rounded-xl border border-slate-800/90 bg-slate-950/60 p-2.5 flex flex-col justify-between gap-2">
          <div className="flex items-center justify-between">
            <span className="inline-flex items-center gap-1.5 font-medium text-slate-200">
              <ShieldAlert
                className={`w-3.5 h-3.5 ${
                  accessibilityTrusted ? "text-emerald-400" : "text-amber-400"
                }`}
              />
              2. OS Input Permission
            </span>
            {accessibilityTrusted && <CheckCircle2 className="w-4 h-4 text-emerald-400" />}
          </div>
          {accessibilityTrusted ? (
            <div className="text-[11px] text-emerald-300">
              Accessibility permission granted — ready to cross seams.
            </div>
          ) : (
            <button
              type="button"
              onClick={onRequestAccessibility}
              className="w-full rounded-lg bg-amber-500/20 hover:bg-amber-500/30 border border-amber-400/50 text-amber-200 font-medium py-1 px-2.5 transition cursor-pointer"
            >
              Grant Accessibility Permission
            </button>
          )}
        </div>

        {/* Step 3: Auto-Start + Firewall */}
        <div className="rounded-xl border border-slate-800/90 bg-slate-950/60 p-2.5 flex flex-col justify-between gap-2">
          <div className="flex items-center gap-1.5 font-medium text-slate-200">
            <Power className="w-3.5 h-3.5 text-emerald-400" />
            3. Auto-Start & Firewall
          </div>
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={() => onInstallAutostart(pairCode)}
              className="flex-1 rounded-lg bg-emerald-500/20 hover:bg-emerald-500/30 border border-emerald-400/50 text-emerald-200 font-medium py-1 px-2 transition cursor-pointer"
            >
              Enable Auto-Start
            </button>
            <button
              type="button"
              onClick={onUninstallAutostart}
              title="Remove auto-start service"
              className="rounded-lg bg-slate-900 hover:bg-rose-500/20 border border-slate-700 hover:border-rose-500/40 text-slate-400 hover:text-rose-300 p-1.5 transition cursor-pointer"
            >
              <Trash2 className="w-3.5 h-3.5" />
            </button>
          </div>
        </div>
      </div>
    </div>
  );
};
