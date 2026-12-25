import React, { useCallback, useEffect, useMemo, useState } from "react";
import { ArrowRightLeft, Keyboard, Layers, LayoutGrid, RefreshCw, Rocket } from "lucide-react";
import {
  DEFAULT_KEY_RULES,
  DEMO_SNAPSHOT,
  fetchStatus,
  installAutostart,
  isTauriRuntime,
  requestAccessibility,
  setCursorLock,
  setDisplayOrigin,
  setEdgePushPx,
  setGestureMode,
  setKeyRules,
  startMeshDaemon,
  stopMeshDaemon,
  switchHost,
  uninstallAutostart,
} from "./api";
import { DisplayCanvas } from "./components/DisplayCanvas";
import { KeymapPanel } from "./components/KeymapPanel";
import { OnboardingBanner } from "./components/OnboardingBanner";
import { PeersPanel } from "./components/PeersPanel";
import { SettingsPanel } from "./components/SettingsPanel";
import type { DaemonStatusSnapshot, GestureMode, KeyRuleConfig, OsKind } from "./types";

export const App: React.FC = () => {
  const inTauri = useMemo(() => isTauriRuntime(), []);
  const [snapshot, setSnapshot] = useState<DaemonStatusSnapshot>(DEMO_SNAPSHOT);
  const [daemonOnline, setDaemonOnline] = useState<boolean>(false);
  const [activeView, setActiveView] = useState<"desk" | "keymap">("desk");
  const [showSetup, setShowSetup] = useState<boolean>(false);
  const [dismissedSetup, setDismissedSetup] = useState<boolean>(false);
  const [toast, setToast] = useState<string | null>(null);

  const showToast = useCallback((msg: string) => {
    setToast(msg);
    window.setTimeout(() => {
      setToast((cur) => (cur === msg ? null : cur));
    }, 2600);
  }, []);

  const refresh = useCallback(async () => {
    if (!inTauri) return;
    try {
      const reply = await fetchStatus();
      if (reply.snapshot) {
        setSnapshot(reply.snapshot);
        setDaemonOnline(true);
      }
    } catch {
      setDaemonOnline(false);
    }
  }, [inTauri]);

  useEffect(() => {
    refresh();
    if (!inTauri) return;
    const timer = window.setInterval(refresh, 1500);
    return () => window.clearInterval(timer);
  }, [inTauri, refresh]);

  const hostMeta = useMemo(() => {
    const map: Record<string, { name: string; os: OsKind; colorIndex: number }> = {
      [snapshot.host_id]: { name: snapshot.host_name, os: snapshot.os, colorIndex: 0 },
    };
    snapshot.peers.forEach((p, idx) => {
      map[p.host_id] = { name: p.host_name, os: p.os, colorIndex: idx + 1 };
    });
    return map;
  }, [snapshot]);

  const activeHostId = snapshot.active_target_host_id ?? snapshot.host_id;

  const handleCommitOrigin = async (
    hostId: string,
    displayId: string,
    xMm: number,
    yMm: number
  ) => {
    // Optimistically update canvas immediately for zero-lag drag feel.
    setSnapshot((prev) => ({
      ...prev,
      displays: prev.displays.map((d) =>
        d.host_id === hostId && d.display_id === displayId
          ? { ...d, canvas_origin_mm: { x: xMm, y: yMm } }
          : d
      ),
    }));

    if (!inTauri) {
      showToast(`Preview: moved ${displayId} -> (${Math.round(xMm)}, ${Math.round(yMm)}) mm`);
      return;
    }
    try {
      const res = await setDisplayOrigin(hostId, displayId, xMm, yMm);
      if (res.snapshot) setSnapshot(res.snapshot);
      showToast(`Saved ${displayId} layout (${Math.round(xMm)}, ${Math.round(yMm)}) mm`);
    } catch (err) {
      showToast(`Layout update failed: ${String(err)}`);
    }
  };

  const handleSwitchHost = async (targetHostId?: string | null) => {
    if (!inTauri) {
      setSnapshot((prev) => {
        const ids = [null, ...prev.peers.map((p) => p.host_id)];
        const nextTarget =
          targetHostId !== undefined
            ? targetHostId === prev.active_target_host_id
              ? null
              : targetHostId
            : ids[(ids.indexOf(prev.active_target_host_id ?? null) + 1) % ids.length];
        return {
          ...prev,
          active_target_host_id: nextTarget,
          control_state: nextTarget ? `sending->${nextTarget}` : "local",
        };
      });
      return;
    }
    try {
      const res = await switchHost(targetHostId);
      if (res.snapshot) setSnapshot(res.snapshot);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleToggleLock = async () => {
    if (!inTauri) {
      setSnapshot((prev) => ({ ...prev, cursor_locked: !prev.cursor_locked }));
      return;
    }
    try {
      const res = await setCursorLock(null);
      if (res.snapshot) setSnapshot(res.snapshot);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleEdgePushChange = async (px: number) => {
    setSnapshot((prev) => ({ ...prev, edge_push_px: px }));
    if (!inTauri) return;
    try {
      const res = await setEdgePushPx(px);
      if (res.snapshot) setSnapshot(res.snapshot);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleGestureModeChange = async (mode: GestureMode) => {
    setSnapshot((prev) => ({ ...prev, gesture_mode: mode }));
    if (!inTauri) return;
    try {
      const res = await setGestureMode(mode);
      if (res.snapshot) setSnapshot(res.snapshot);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleKeyRulesUpdate = async (next: KeyRuleConfig, toastMsg?: string) => {
    setSnapshot((prev) => ({ ...prev, key_rules: next }));
    if (!inTauri) {
      if (toastMsg) showToast(`Preview: ${toastMsg}`);
      return;
    }
    try {
      const res = await setKeyRules(next);
      if (res.snapshot) setSnapshot(res.snapshot);
      if (toastMsg) showToast(toastMsg);
    } catch (err) {
      showToast(`Keymap update failed: ${String(err)}`);
    }
  };

  const handleStartDaemon = async (pairCode: string) => {
    if (!inTauri) {
      showToast(`Preview: would start daemon with pair code ${pairCode}`);
      return;
    }
    try {
      if (daemonOnline) {
        await stopMeshDaemon().catch(() => {});
      }
      const msg = await startMeshDaemon(pairCode);
      showToast(msg);
      window.setTimeout(refresh, 1000);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleRequestAccessibility = async () => {
    if (!inTauri) {
      showToast("Preview: opens macOS Privacy -> Accessibility prompt inside Desktop app");
      return;
    }
    try {
      const msg = await requestAccessibility();
      showToast(msg);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleInstallAutostart = async (pairCode: string) => {
    if (!inTauri) {
      showToast(`Preview: would install OS auto-start & firewall rule (code ${pairCode})`);
      return;
    }
    try {
      const msg = await installAutostart(pairCode);
      showToast(msg || "Installed auto-start & firewall rules");
      window.setTimeout(refresh, 1000);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleUninstallAutostart = async () => {
    if (!inTauri) {
      showToast("Preview: would remove OS auto-start service");
      return;
    }
    try {
      const msg = await uninstallAutostart();
      showToast(msg || "Removed auto-start service");
    } catch (err) {
      showToast(String(err));
    }
  };

  const inputCaptureReady =
    snapshot.accessibility_trusted &&
    (snapshot.input_monitoring_trusted ?? true) &&
    (snapshot.capture_active ?? true);
  const needsAttention = inTauri && (!daemonOnline || !inputCaptureReady);
  const setupVisible = showSetup || (needsAttention && !dismissedSetup);

  const handleStopDaemon = async () => {
    try {
      await stopMeshDaemon();
      setDaemonOnline(false);
      showToast("Stopped Rimless mesh daemon");
    } catch (err) {
      showToast(String(err));
    }
  };

  return (
    <div className="min-h-screen flex flex-col bg-[#090b10] text-slate-100 p-4 gap-4">
      {/* Top Bar */}
      <header className="flex items-center justify-between px-1">
        <div className="flex items-center gap-3">
          <div className="w-9 h-9 rounded-xl bg-gradient-to-br from-sky-500 to-emerald-400 flex items-center justify-center shadow-lg shadow-sky-500/20">
            <Layers className="w-5 h-5 text-slate-950" />
          </div>
          <div>
            <div className="flex items-center gap-2">
              <h1 className="text-base font-bold tracking-tight text-white">Rimless</h1>
              <span className="text-[11px] font-mono px-1.5 py-0.5 rounded bg-slate-800 text-slate-400">
                v{snapshot.version}
              </span>
              {!inTauri && (
                <span className="text-[11px] px-2 py-0.5 rounded-full bg-sky-500/15 text-sky-300 border border-sky-500/30">
                  Interactive 3-Host Preview
                </span>
              )}
            </div>
            <p className="text-xs text-slate-400">
              One desk, zero borders — true physical millimeter multi-OS mesh KVM
            </p>
          </div>
        </div>

        <div className="flex items-center gap-2">
          {/* View Switcher: Desk Layout vs Keymap & IME */}
          <div className="inline-flex rounded-xl border border-slate-800 bg-slate-950 p-0.5">
            <button
              type="button"
              onClick={() => setActiveView("desk")}
              className={`inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs font-medium transition cursor-pointer ${
                activeView === "desk"
                  ? "bg-slate-800 text-white"
                  : "text-slate-400 hover:text-slate-200"
              }`}
            >
              <LayoutGrid className="w-3.5 h-3.5" />
              Desk Layout
            </button>
            <button
              type="button"
              onClick={() => setActiveView("keymap")}
              className={`inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs font-medium transition cursor-pointer ${
                activeView === "keymap"
                  ? "bg-slate-800 text-white"
                  : "text-slate-400 hover:text-slate-200"
              }`}
            >
              <Keyboard className="w-3.5 h-3.5" />
              Keymap & IME
            </button>
          </div>

          <button
            type="button"
            onClick={() => {
              setDismissedSetup(false);
              setShowSetup((v) => !v);
            }}
            className="inline-flex items-center gap-1.5 rounded-xl border border-slate-800 bg-slate-900 hover:bg-slate-800 text-slate-200 text-xs font-medium px-3 py-2 transition cursor-pointer"
          >
            <Rocket className="w-3.5 h-3.5 text-sky-400" />
            Setup
          </button>
          <button
            type="button"
            onClick={() => handleSwitchHost(undefined)}
            className="inline-flex items-center gap-1.5 rounded-xl bg-sky-500 hover:bg-sky-400 text-slate-950 font-semibold text-xs px-3.5 py-2 transition shadow-lg shadow-sky-500/20 cursor-pointer"
          >
            <ArrowRightLeft className="w-3.5 h-3.5" />
            Cycle Active Host
          </button>
          <button
            type="button"
            onClick={refresh}
            title="Refresh daemon status"
            className="inline-flex items-center justify-center rounded-xl border border-slate-800 bg-slate-900 hover:bg-slate-800 text-slate-300 p-2 transition cursor-pointer"
          >
            <RefreshCw className="w-4 h-4" />
          </button>
        </div>
      </header>

      {/* One-Click Onboarding / Auto-Start Checklist */}
      {setupVisible && (
        <OnboardingBanner
          daemonOnline={daemonOnline}
          accessibilityTrusted={inputCaptureReady}
          inTauri={inTauri}
          onStartDaemon={handleStartDaemon}
          onRequestAccessibility={handleRequestAccessibility}
          onInstallAutostart={handleInstallAutostart}
          onUninstallAutostart={handleUninstallAutostart}
          onDismiss={() => {
            setShowSetup(false);
            setDismissedSetup(true);
          }}
        />
      )}

      {/* Main Workspace: Desk Layout OR Keymap & IME Studio */}
      {activeView === "desk" ? (
        <main className="flex-1 grid grid-cols-1 lg:grid-cols-12 gap-4 min-h-0">
          <section className="lg:col-span-8 min-h-[460px]">
            <DisplayCanvas
              localHostId={snapshot.host_id}
              activeHostId={activeHostId}
              displays={snapshot.displays}
              hostMeta={hostMeta}
              onCommitOrigin={handleCommitOrigin}
            />
          </section>

          <aside className="lg:col-span-4 flex flex-col gap-4">
            <PeersPanel
              snapshot={snapshot}
              daemonOnline={daemonOnline}
              previewMode={!inTauri}
              onSwitchHost={handleSwitchHost}
              onStartDaemon={handleStartDaemon}
              onStopDaemon={handleStopDaemon}
            />
            <SettingsPanel
              snapshot={snapshot}
              onToggleLock={handleToggleLock}
              onEdgePushChange={handleEdgePushChange}
              onGestureModeChange={handleGestureModeChange}
            />
          </aside>
        </main>
      ) : (
        <main className="flex-1 min-h-0">
          <KeymapPanel
            keyRules={snapshot.key_rules ?? DEFAULT_KEY_RULES}
            onUpdate={handleKeyRulesUpdate}
          />
        </main>
      )}

      {/* Floating Toast */}
      {toast && (
        <div className="fixed bottom-5 right-5 z-50 rounded-xl border border-sky-500/40 bg-slate-900/95 px-4 py-2 text-xs text-sky-200 shadow-2xl backdrop-blur">
          {toast}
        </div>
      )}
    </div>
  );
};

export default App;
