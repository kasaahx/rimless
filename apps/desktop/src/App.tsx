import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Check,
  Keyboard,
  Laptop,
  Layers,
  LayoutGrid,
  Moon,
  ShieldAlert,
  ShieldCheck,
  Sun,
  SunMoon,
  X,
} from "lucide-react";
import {
  approvePeer,
  connectPeer,
  DEFAULT_HOTKEYS,
  DEFAULT_KEY_RULES,
  DEFAULT_SCROLL_PROFILE,
  DEMO_SNAPSHOT,
  exportDiagnostics,
  fetchLogs,
  fetchStatus,
  installAutostart,
  isTauriRuntime,
  openInputMonitoringSettings,
  pickAndSendFile,
  rejectPeer,
  requestAccessibility,
  resetLayout,
  revokePeer,
  type SafetyPatch,
  setCursorLock,
  setDisplayOrigin,
  setGestureMode,
  setHotkeys,
  setKeyRules,
  setPairCode,
  setSafety,
  setScrollProfiles,
  startMeshDaemon,
  stopMeshDaemon,
  switchHost,
  uninstallAutostart,
} from "./api";
import { DevicesView } from "./components/DevicesView";
import { DisplayCanvas } from "./components/DisplayCanvas";
import { GeneralSafetyView } from "./components/GeneralSafetyView";
import { KeyboardScrollView } from "./components/KeyboardScrollView";
import { COPY, detectInitialLocale, type Locale } from "./i18n";
import type {
  DaemonStatusSnapshot,
  GestureMode,
  HotkeysConfig,
  KeyRuleConfig,
  OsKind,
  ScrollProfile,
} from "./types";

type NavSection = "displays" | "devices" | "keyboard" | "general";
type ThemePref = "auto" | "light" | "dark";

function detectInitialTheme(): ThemePref {
  if (typeof window === "undefined") return "auto";
  const saved = window.localStorage.getItem("rimless-theme");
  if (saved === "light" || saved === "dark" || saved === "auto") return saved;
  return "auto";
}

export const App: React.FC = () => {
  const inTauri = useMemo(() => isTauriRuntime(), []);
  const [snapshot, setSnapshot] = useState<DaemonStatusSnapshot>(DEMO_SNAPSHOT);
  const [daemonOnline, setDaemonOnline] = useState<boolean>(!inTauri);
  const [section, setSection] = useState<NavSection>("displays");
  const [locale, setLocale] = useState<Locale>(detectInitialLocale);
  const [theme, setTheme] = useState<ThemePref>(detectInitialTheme);
  const [toast, setToast] = useState<string | null>(null);

  const t = COPY[locale];

  // Apply adaptive Apple Light / Dark mode to <html>
  useEffect(() => {
    window.localStorage.setItem("rimless-theme", theme);
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      const dark = theme === "dark" || (theme === "auto" && mq.matches);
      document.documentElement.classList.toggle("dark", dark);
    };
    apply();
    mq.addEventListener("change", apply);
    return () => mq.removeEventListener("change", apply);
  }, [theme]);

  useEffect(() => {
    window.localStorage.setItem("rimless-locale", locale);
    document.documentElement.lang = locale === "zh" ? "zh-CN" : "en";
  }, [locale]);

  const showToast = useCallback((msg: string) => {
    setToast(msg);
    window.setTimeout(() => {
      setToast((cur) => (cur === msg ? null : cur));
    }, 2400);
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
    setSnapshot((prev) => ({
      ...prev,
      displays: prev.displays.map((d) =>
        d.host_id === hostId && d.display_id === displayId
          ? { ...d, canvas_origin_mm: { x: xMm, y: yMm } }
          : d
      ),
    }));
    if (!inTauri) {
      showToast(t.displays.savedToast);
      return;
    }
    try {
      const res = await setDisplayOrigin(hostId, displayId, xMm, yMm);
      if (res.snapshot) setSnapshot(res.snapshot);
      showToast(t.displays.savedToast);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleResetLayout = async () => {
    if (!inTauri) {
      setSnapshot(DEMO_SNAPSHOT);
      showToast(t.displays.resetToast);
      return;
    }
    try {
      const res = await resetLayout();
      if (res.snapshot) setSnapshot(res.snapshot);
      showToast(t.displays.resetToast);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleSwitchHost = async (targetHostId?: string | null) => {
    if (!inTauri) {
      setSnapshot((prev) => {
        const nextTarget =
          targetHostId === prev.host_id
            ? null
            : targetHostId ?? prev.peers[0]?.host_id ?? null;
        return {
          ...prev,
          active_target_host_id: nextTarget,
          control_state: nextTarget ? "sending" : "local",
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

  const handleUpdateSafety = async (opts: SafetyPatch) => {
    setSnapshot((prev) => ({
      ...prev,
      edge_push_px: opts.edgePushPx ?? prev.edge_push_px,
      dead_corner_mm: opts.deadCornerMm ?? prev.dead_corner_mm,
      switch_delay_ms: opts.switchDelayMs ?? prev.switch_delay_ms,
      double_tap_to_switch: opts.doubleTapToSwitch ?? prev.double_tap_to_switch,
      shake_to_recall: opts.shakeToRecall ?? prev.shake_to_recall,
      prevent_fullscreen_crossing:
        opts.preventFullscreenCrossing ?? prev.prevent_fullscreen_crossing,
      normalize_pointer_speed: opts.normalizePointerSpeed ?? prev.normalize_pointer_speed,
      clipboard_enabled: opts.clipboardEnabled ?? prev.clipboard_enabled,
      clipboard_max_mb: opts.clipboardMaxMb ?? prev.clipboard_max_mb,
      sync_lock_keys: opts.syncLockKeys ?? prev.sync_lock_keys,
      sync_screen_lock: opts.syncScreenLock ?? prev.sync_screen_lock,
      start_minimized: opts.startMinimized ?? prev.start_minimized,
    }));
    if (!inTauri) return;
    try {
      const res = await setSafety(opts);
      if (res.snapshot) setSnapshot(res.snapshot);
    } catch (err) {
      showToast(String(err));
    }
  };

  const hotkeysRef = useRef<HotkeysConfig>(DEFAULT_HOTKEYS);
  useEffect(() => {
    if (snapshot.hotkeys) {
      hotkeysRef.current = snapshot.hotkeys;
    }
  }, [snapshot.hotkeys]);

  const handleUpdateHotkeys = async (patch: Partial<HotkeysConfig>) => {
    const nextHotkeys: HotkeysConfig = { ...hotkeysRef.current, ...patch };
    hotkeysRef.current = nextHotkeys;
    setSnapshot((prev) => ({ ...prev, hotkeys: nextHotkeys }));
    if (!inTauri) return;
    try {
      const res = await setHotkeys(nextHotkeys);
      if (res.snapshot) setSnapshot(res.snapshot);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleUpdateScroll = async (mouseWheel: ScrollProfile, trackpad: ScrollProfile) => {
    setSnapshot((prev) => ({
      ...prev,
      mouse_wheel_scroll: mouseWheel,
      trackpad_scroll: trackpad,
    }));
    if (!inTauri) return;
    try {
      const res = await setScrollProfiles(mouseWheel, trackpad);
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
      if (toastMsg) showToast(toastMsg);
      return;
    }
    try {
      const res = await setKeyRules(next);
      if (res.snapshot) setSnapshot(res.snapshot);
      if (toastMsg) showToast(toastMsg);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleSavePairCode = async (code: string) => {
    setSnapshot((prev) => ({ ...prev, pair_code: code }));
    if (!inTauri) {
      showToast(locale === "zh" ? `已更新配对码：${code}` : `Updated pairing code: ${code}`);
      return;
    }
    try {
      if (daemonOnline) {
        await setPairCode(code).catch(() => {});
        await stopMeshDaemon().catch(() => {});
      }
      await startMeshDaemon(code);
      showToast(
        locale === "zh"
          ? `已保存配对码 ${code} 并重启服务`
          : `Saved pairing code ${code} & restarted daemon`
      );
      window.setTimeout(refresh, 1000);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleConnectPeer = async (addr: string) => {
    if (!inTauri) {
      setSnapshot((prev) => ({
        ...prev,
        manual_peers: [...(prev.manual_peers ?? []), addr],
      }));
      showToast(locale === "zh" ? `正在连接 ${addr}…` : `Connecting to ${addr}…`);
      return;
    }
    try {
      const res = await connectPeer(addr);
      if (res.snapshot) setSnapshot(res.snapshot);
      showToast(locale === "zh" ? `正在连接 ${addr}…` : `Dialing ${addr}…`);
      window.setTimeout(refresh, 1500);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleStartDaemon = async () => {
    if (!inTauri) {
      setDaemonOnline(true);
      return;
    }
    try {
      if (daemonOnline) {
        await stopMeshDaemon().catch(() => {});
      }
      await startMeshDaemon(snapshot.pair_code);
      showToast(locale === "zh" ? "后台服务已启动" : "Daemon started");
      window.setTimeout(refresh, 1000);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleStopDaemon = async () => {
    if (!inTauri) {
      setDaemonOnline(false);
      return;
    }
    try {
      await stopMeshDaemon();
      setDaemonOnline(false);
      showToast(locale === "zh" ? "后台服务已停止" : "Daemon stopped");
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleRequestAccessibility = async () => {
    if (!inTauri) return;
    try {
      const msg = await requestAccessibility();
      showToast(msg);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleOpenInputMonitoring = async () => {
    if (!inTauri) return;
    try {
      const msg = await openInputMonitoringSettings();
      showToast(msg);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleInstallAutostart = async () => {
    if (!inTauri) {
      showToast(locale === "zh" ? "预览模式：将安装开机自启" : "Preview: installs auto-start");
      return;
    }
    try {
      const msg = await installAutostart(snapshot.pair_code);
      showToast(msg || (locale === "zh" ? "已开启开机自启" : "Auto-start enabled"));
      window.setTimeout(refresh, 1000);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleUninstallAutostart = async () => {
    if (!inTauri) {
      showToast(locale === "zh" ? "预览模式：将关闭开机自启" : "Preview: removes auto-start");
      return;
    }
    try {
      const msg = await uninstallAutostart();
      showToast(msg || (locale === "zh" ? "已关闭开机自启" : "Auto-start removed"));
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleApprovePeer = async (hostId: string) => {
    if (!inTauri) {
      setSnapshot((prev) => ({
        ...prev,
        pending_peers: (prev.pending_peers ?? []).filter((p) => p.host_id !== hostId),
      }));
      showToast(t.devices.approvedToast);
      return;
    }
    try {
      const res = await approvePeer(hostId);
      if (res.snapshot) setSnapshot(res.snapshot);
      showToast(t.devices.approvedToast);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleRejectPeer = async (hostId: string) => {
    if (!inTauri) {
      setSnapshot((prev) => ({
        ...prev,
        pending_peers: (prev.pending_peers ?? []).filter((p) => p.host_id !== hostId),
      }));
      showToast(t.devices.rejectedToast);
      return;
    }
    try {
      const res = await rejectPeer(hostId);
      if (res.snapshot) setSnapshot(res.snapshot);
      showToast(t.devices.rejectedToast);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleRevokePeer = async (hostId: string) => {
    if (!inTauri) {
      setSnapshot((prev) => ({
        ...prev,
        peers: prev.peers.filter((p) => p.host_id !== hostId),
      }));
      showToast(t.devices.revokedToast);
      return;
    }
    try {
      const res = await revokePeer(hostId);
      if (res.snapshot) setSnapshot(res.snapshot);
      showToast(t.devices.revokedToast);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handlePickAndSendFile = async (targetHostId: string) => {
    if (!inTauri) {
      showToast(t.devices.fileSentToast);
      return;
    }
    try {
      const res = await pickAndSendFile(targetHostId);
      if (res.cancelled) return;
      if (res.snapshot) setSnapshot(res.snapshot);
      showToast(res.message || t.devices.fileSentToast);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleFetchLogs = useCallback(async () => {
    if (!inTauri) return [];
    try {
      const res = await fetchLogs(0, 200);
      return res.logs ?? [];
    } catch {
      return [];
    }
  }, [inTauri]);

  const handleExportDiagnostics = useCallback(async () => {
    if (!inTauri) {
      showToast(t.general.diagCopiedToast);
      return;
    }
    try {
      const res = await exportDiagnostics();
      if (res.diagnostics) {
        await navigator.clipboard.writeText(res.diagnostics);
        showToast(t.general.diagCopiedToast);
      }
    } catch (err) {
      showToast(String(err));
    }
  }, [inTauri, showToast, t.general.diagCopiedToast]);

  const pendingPeers = snapshot.pending_peers ?? [];

  const permissionsOk =
    snapshot.accessibility_trusted &&
    (snapshot.input_monitoring_trusted ?? true) &&
    (snapshot.capture_active ?? true);

  const navItems: Array<{
    id: NavSection;
    label: string;
    icon: React.ReactNode;
    badge?: string;
    badgeTone?: "amber" | "default";
  }> = [
    {
      id: "displays",
      label: t.nav.displays,
      icon: <LayoutGrid className="w-4 h-4" />,
    },
    {
      id: "devices",
      label: t.nav.devices,
      icon: <Laptop className="w-4 h-4" />,
      badge:
        pendingPeers.length > 0
          ? `${pendingPeers.length}!`
          : snapshot.peers.length > 0
          ? String(snapshot.peers.length)
          : undefined,
      badgeTone: pendingPeers.length > 0 ? "amber" : "default",
    },
    {
      id: "keyboard",
      label: t.nav.keyboard,
      icon: <Keyboard className="w-4 h-4" />,
    },
    {
      id: "general",
      label: t.nav.general,
      icon: <ShieldCheck className="w-4 h-4" />,
      badge: inTauri && !permissionsOk ? "!" : undefined,
      badgeTone: inTauri && !permissionsOk ? "amber" : "default",
    },
  ];

  const cycleTheme = () => {
    setTheme((prev) => (prev === "auto" ? "light" : prev === "light" ? "dark" : "auto"));
  };

  const statusDotClass = !daemonOnline
    ? "bg-[var(--red)]"
    : snapshot.peers.length > 0
    ? "bg-[var(--green)]"
    : "bg-[var(--amber)]";

  const statusLabel = !inTauri
    ? t.status.preview
    : !daemonOnline
    ? t.status.offline
    : snapshot.peers.length > 0
    ? t.status.connectedCount(snapshot.peers.length)
    : t.status.waiting;

  return (
    <div className="h-screen w-screen flex overflow-hidden bg-[var(--bg-window)] text-[var(--text-primary)]">
      {/* Apple macOS System Settings Sidebar */}
      <aside className="w-[232px] shrink-0 bg-[var(--bg-sidebar)] border-r border-[var(--border-hairline)] flex flex-col justify-between p-3.5">
        <div className="space-y-5">
          {/* App Identity & Live Status */}
          <div className="flex items-center gap-2.5 px-1.5 pt-1">
            <div className="w-9 h-9 rounded-[10px] bg-gradient-to-br from-[#007aff] to-[#5856d6] flex items-center justify-center shadow-sm text-white shrink-0">
              <Layers className="w-5 h-5" />
            </div>
            <div className="min-w-0">
              <div className="text-[15px] font-semibold tracking-tight leading-tight">Rimless</div>
              <div className="flex items-center gap-1.5 mt-0.5 text-[11px] text-[var(--text-secondary)] truncate">
                <span className={`w-1.5 h-1.5 rounded-full shrink-0 ${statusDotClass}`} />
                <span className="truncate">{statusLabel}</span>
              </div>
            </div>
          </div>

          {/* Navigation Items */}
          <nav className="space-y-1">
            {navItems.map((item) => {
              const active = section === item.id;
              return (
                <button
                  key={item.id}
                  type="button"
                  onClick={() => setSection(item.id)}
                  className={`w-full flex items-center justify-between px-2.5 py-2 rounded-lg text-[13px] font-medium transition cursor-pointer ${
                    active
                      ? "bg-[var(--accent)] text-white shadow-xs"
                      : "text-[var(--text-primary)] hover:bg-black/5 dark:hover:bg-white/5"
                  }`}
                >
                  <span className="flex items-center gap-2.5">
                    <span className={active ? "text-white" : "text-[var(--accent)]"}>
                      {item.icon}
                    </span>
                    {item.label}
                  </span>
                  {item.badge && (
                    <span
                      className={`text-[11px] font-semibold px-1.5 py-0.2 rounded-full ${
                        active
                          ? "bg-white/25 text-white"
                          : item.badgeTone === "amber"
                          ? "bg-[var(--amber-soft)] text-[var(--amber)]"
                          : "bg-[var(--bg-card)] text-[var(--text-secondary)]"
                      }`}
                    >
                      {item.badge}
                    </span>
                  )}
                </button>
              );
            })}
          </nav>
        </div>

        {/* Sidebar Footer: Theme, Language & Version */}
        <div className="space-y-2.5 pt-3 border-t border-[var(--border-hairline)]">
          <div className="flex items-center justify-between gap-1.5">
            <button
              type="button"
              onClick={cycleTheme}
              className="flex-1 inline-flex items-center justify-center gap-1.5 rounded-lg bg-[var(--bg-card)] border border-[var(--border-hairline)] py-1.5 text-[11px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] transition cursor-pointer"
            >
              {theme === "light" ? (
                <Sun className="w-3.5 h-3.5" />
              ) : theme === "dark" ? (
                <Moon className="w-3.5 h-3.5" />
              ) : (
                <SunMoon className="w-3.5 h-3.5" />
              )}
              {t.theme[theme]}
            </button>

            <button
              type="button"
              onClick={() => setLocale((l) => (l === "zh" ? "en" : "zh"))}
              className="flex-1 inline-flex items-center justify-center rounded-lg bg-[var(--bg-card)] border border-[var(--border-hairline)] py-1.5 text-[11px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] transition cursor-pointer"
            >
              {locale === "zh" ? "中 / EN" : "EN / 中"}
            </button>
          </div>
          <div className="px-1 flex items-center justify-between text-[11px] text-[var(--text-tertiary)]">
            <span>{snapshot.host_name}</span>
            <span>v{snapshot.version}</span>
          </div>
        </div>
      </aside>

      {/* Main Content Area */}
      <main className="flex-1 flex flex-col min-w-0 overflow-y-auto p-6">
        {/* Contextual Action Banner (only shown when daemon offline or macOS permission missing) */}
        {inTauri && !daemonOnline && (
          <div className="mb-5 rounded-xl border border-[var(--amber)]/40 bg-[var(--amber-soft)] px-4 py-3 flex flex-wrap items-center justify-between gap-3">
            <div className="flex items-center gap-2.5">
              <AlertTriangle className="w-4 h-4 text-[var(--amber)] shrink-0" />
              <div>
                <div className="text-[13px] font-semibold text-[var(--text-primary)]">
                  {t.permissionBanner.daemonStoppedTitle}
                </div>
                <div className="text-[12px] text-[var(--text-secondary)]">
                  {t.permissionBanner.daemonStoppedDesc}
                </div>
              </div>
            </div>
            <button
              type="button"
              onClick={handleStartDaemon}
              className="rounded-lg bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[12px] font-medium px-3.5 py-1.5 transition cursor-pointer"
            >
              {t.permissionBanner.startNow}
            </button>
          </div>
        )}

        {inTauri && daemonOnline && !permissionsOk && (
          <div className="mb-5 rounded-xl border border-[var(--amber)]/40 bg-[var(--amber-soft)] px-4 py-3 flex flex-wrap items-center justify-between gap-3">
            <div className="flex items-center gap-2.5">
              <AlertTriangle className="w-4 h-4 text-[var(--amber)] shrink-0" />
              <div>
                <div className="text-[13px] font-semibold text-[var(--text-primary)]">
                  {t.permissionBanner.title}
                </div>
                <div className="text-[12px] text-[var(--text-secondary)]">
                  {t.permissionBanner.desc}
                </div>
              </div>
            </div>
            <div className="flex items-center gap-2">
              {!snapshot.accessibility_trusted && (
                <button
                  type="button"
                  onClick={handleRequestAccessibility}
                  className="rounded-lg bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[12px] font-medium px-3 py-1.5 transition cursor-pointer"
                >
                  {t.permissionBanner.openAx}
                </button>
              )}
              {snapshot.os === "MacOS" && !(snapshot.input_monitoring_trusted ?? true) && (
                <button
                  type="button"
                  onClick={handleOpenInputMonitoring}
                  className="rounded-lg bg-[var(--bg-card)] border border-[var(--border-hairline)] text-[var(--text-primary)] text-[12px] font-medium px-3 py-1.5 transition cursor-pointer"
                >
                  {t.permissionBanner.openInput}
                </button>
              )}
            </div>
          </div>
        )}

        {inTauri && daemonOnline && permissionsOk && snapshot.secure_input_active && (
          <div className="mb-5 rounded-xl border border-[var(--amber)]/40 bg-[var(--amber-soft)] px-4 py-3 flex items-center gap-2.5">
            <AlertTriangle className="w-4 h-4 text-[var(--amber)] shrink-0" />
            <div>
              <div className="text-[13px] font-semibold text-[var(--text-primary)]">
                {t.permissionBanner.secureInputTitle}
              </div>
              <div className="text-[12px] text-[var(--text-secondary)]">
                {t.permissionBanner.secureInputDesc}
              </div>
            </div>
          </div>
        )}

        {/* Global Pending Pairing Approval Banner (visible across every tab) */}
        {pendingPeers.length > 0 && (
          <div className="mb-5 space-y-2.5">
            {pendingPeers.map((p) => (
              <div
                key={p.host_id}
                className={`rounded-xl border px-4 py-3 flex flex-wrap items-center justify-between gap-3 ${
                  p.key_changed
                    ? "border-[var(--red)]/50 bg-[var(--red)]/10"
                    : "border-[var(--accent)]/40 bg-[var(--accent-soft)]"
                }`}
              >
                <div className="flex items-center gap-2.5 min-w-0">
                  <ShieldAlert
                    className={`w-4 h-4 shrink-0 ${
                      p.key_changed ? "text-[var(--red)]" : "text-[var(--accent)]"
                    }`}
                  />
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-center gap-2 text-[13px] font-semibold text-[var(--text-primary)]">
                      <span>
                        {t.devices.pendingBannerTitle}：{p.host_name} ({p.os === "MacOS" ? "macOS" : p.os})
                      </span>
                      <span className="font-mono text-[11px] px-2 py-0.5 rounded-full bg-[var(--bg-card)] border border-[var(--border-hairline)]">
                        SAS {p.sas_code.length === 6 ? `${p.sas_code.slice(0, 3)} ${p.sas_code.slice(3)}` : p.sas_code}
                      </span>
                      {p.key_changed && (
                        <span className="text-[11px] text-[var(--red)]">
                          {t.devices.keyChangedWarn}
                        </span>
                      )}
                    </div>
                    <div className="text-[12px] text-[var(--text-secondary)] font-mono truncate">
                      {p.remote_addr} · fp:{p.fingerprint}
                    </div>
                  </div>
                </div>
                <div className="flex items-center gap-2 shrink-0">
                  <button
                    type="button"
                    onClick={() => handleRejectPeer(p.host_id)}
                    className="inline-flex items-center gap-1 rounded-lg bg-[var(--bg-card)] border border-[var(--border-strong)] hover:bg-[var(--bg-input)] text-[var(--text-primary)] text-[12px] font-medium px-3 py-1.5 transition cursor-pointer"
                  >
                    <X className="w-3.5 h-3.5" />
                    {t.devices.rejectBtn}
                  </button>
                  <button
                    type="button"
                    onClick={() => handleApprovePeer(p.host_id)}
                    className="inline-flex items-center gap-1 rounded-lg bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[12px] font-medium px-3.5 py-1.5 transition cursor-pointer"
                  >
                    <Check className="w-3.5 h-3.5" />
                    {t.devices.approveBtn}
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}

        {/* Active Section */}
        <div className="flex-1 min-h-0">
          {section === "displays" && (
            <DisplayCanvas
              locale={locale}
              localHostId={snapshot.host_id}
              localHostName={snapshot.host_name}
              localOs={snapshot.os}
              activeHostId={activeHostId}
              cursorLocked={snapshot.cursor_locked}
              peers={snapshot.peers}
              displays={snapshot.displays}
              hostMeta={hostMeta}
              onCommitOrigin={handleCommitOrigin}
              onResetLayout={handleResetLayout}
              onSwitchHost={handleSwitchHost}
              onToggleLock={handleToggleLock}
              onGoToDevices={() => setSection("devices")}
            />
          )}

          {section === "devices" && (
            <DevicesView
              locale={locale}
              snapshot={snapshot}
              onSwitchHost={handleSwitchHost}
              onSavePairCode={handleSavePairCode}
              onConnectPeer={handleConnectPeer}
              onApprovePeer={handleApprovePeer}
              onRejectPeer={handleRejectPeer}
              onRevokePeer={handleRevokePeer}
              onPickAndSendFile={handlePickAndSendFile}
            />
          )}

          {section === "keyboard" && (
            <KeyboardScrollView
              locale={locale}
              keyRules={snapshot.key_rules ?? DEFAULT_KEY_RULES}
              mouseWheel={snapshot.mouse_wheel_scroll ?? DEFAULT_SCROLL_PROFILE}
              trackpad={snapshot.trackpad_scroll ?? DEFAULT_SCROLL_PROFILE}
              onUpdateKeyRules={handleKeyRulesUpdate}
              onUpdateScroll={handleUpdateScroll}
            />
          )}

          {section === "general" && (
            <GeneralSafetyView
              locale={locale}
              snapshot={snapshot}
              hotkeys={snapshot.hotkeys ?? DEFAULT_HOTKEYS}
              daemonOnline={daemonOnline}
              onUpdateSafety={handleUpdateSafety}
              onUpdateHotkeys={handleUpdateHotkeys}
              onToggleLock={handleToggleLock}
              onGestureModeChange={handleGestureModeChange}
              onRequestAccessibility={handleRequestAccessibility}
              onOpenInputMonitoring={handleOpenInputMonitoring}
              onStartDaemon={handleStartDaemon}
              onStopDaemon={handleStopDaemon}
              onInstallAutostart={handleInstallAutostart}
              onUninstallAutostart={handleUninstallAutostart}
              onFetchLogs={handleFetchLogs}
              onExportDiagnostics={handleExportDiagnostics}
            />
          )}
        </div>
      </main>

      {/* Subtle Apple HUD Toast */}
      {toast && (
        <div
          className="fixed bottom-5 right-6 z-50 rounded-full border border-[var(--border-hairline)] bg-[var(--bg-card)]/95 px-4 py-2 text-[12px] font-medium text-[var(--text-primary)] backdrop-blur-md"
          style={{ boxShadow: "0 8px 28px rgba(0,0,0,0.18)" }}
        >
          {toast}
        </div>
      )}
    </div>
  );
};

export default App;
