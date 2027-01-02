import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { version as appVersion } from "../package.json";
import {
  Activity,
  AlertTriangle,
  ArrowLeftRight,
  Check,
  Clipboard,
  FileDown,
  Keyboard,
  LayoutGrid,
  Moon,
  MousePointer2,
  Network,
  Pause,
  Play,
  Search,
  Settings2,
  ShieldAlert,
  Sun,
  SunMoon,
  X,
} from "lucide-react";
import {
  acceptIncomingFile,
  approvePeer,
  clearClipboardHistory,
  clearDataAndUninstall,
  clearLogs,
  connectPeer,
  DEFAULT_HOTKEYS,
  DEMO_SNAPSHOT,
  exportDiagnostics,
  fetchInputActivity,
  fetchLogs,
  fetchStatus,
  getAutostartStatus,
  installAutostart,
  isTauriRuntime,
  openClipboardImage,
  openConfigDir,
  openReleases,
  releasePlatform,
  openInputMonitoringSettings,
  openScreenCaptureSettings,
  pickAndSendFile,
  pickFileSaveDir,
  pullRemoteContext,
  refreshDiscovery,
  rejectIncomingFile,
  rejectPeer,
  removeDirectAddr,
  requestAccessibility,
  resetLayout,
  resetLocalData,
  resetSettings,
  restartDaemonElevated,
  revokePeer,
  type SafetyPatch,
  setAwdl,
  setClipboardHistoryConfig,
  setContextPullPermission,
  setCursorLock,
  setDeviceName,
  setDisplayOrigins,
  setFileSharing,
  setGestureMode,
  setGestureRules,
  setHotkeys,
  setIncomingFileSharing,
  setKeyRules,
  setPairCode,
  setUiPrefs,
  setPaused,
  setPeerDirection,
  setPeerDisabled,
  setPeerInputOverride,
  setSafety,
  setScrollProfiles,
  setTrayLocale,
  startMeshDaemon,
  stopMeshDaemon,
  switchHost,
  uninstallAutostart,
} from "./api";
import { ActivityLogsView } from "./components/ActivityLogsView";
import { PageHeader } from "./components/AppleControls";
import { BrandMark } from "./components/BrandMark";
import { ClipboardView } from "./components/ClipboardView";
import { CrossingSyncView } from "./components/CrossingSyncView";
import { DevicesView } from "./components/DevicesView";
import { DisplayCanvas } from "./components/DisplayCanvas";
import { GeneralSafetyView } from "./components/GeneralSafetyView";
import { KeyboardScrollView } from "./components/KeyboardScrollView";
import { PointerTrackpadView } from "./components/PointerTrackpadView";
import { checkUpdates } from "./updates";
import { failedPoll, type DaemonStatus } from "./daemonLink";
import { COPY, detectInitialLocale, type Locale } from "./i18n";
import { formatBytes, formatPairCode } from "./utils/format";
import type {
  ClipboardHistoryConfig,
  CommandReply,
  DaemonStatusSnapshot,
  GestureMode,
  GestureRuleConfig,
  HotkeysConfig,
  KeyRuleConfig,
  OsKind,
  PeerDirection,
  PeerInputOverride,
  ScrollProfile,
} from "./types";

type NavSection =
  | "devices"
  | "displays"
  | "crossing"
  | "clipboard"
  | "keyboard"
  | "pointer"
  | "logs"
  | "general";
type ThemePref = "auto" | "light" | "dark";

interface SearchableSetting {
  id: string;
  section: NavSection;
  zhLabel: string;
  enLabel: string;
  keywords: string;
}

const SEARCH_INDEX: SearchableSetting[] = [
  {
    id: "setting-connected-devices",
    section: "devices",
    zhLabel: "设备拓扑 / 控制方向 / 单设备专属键位",
    enLabel: "Device Topology, Control Direction & Per-Device Overrides",
    keywords: "拓扑 方向 单向 双向 谁控制谁 专属 覆盖 topology direction override peer",
  },
  {
    id: "setting-pair-code",
    section: "devices",
    zhLabel: "6 位配对码",
    enLabel: "6-Character Pairing Code",
    keywords: "配对码 pair code pin 连接",
  },
  {
    id: "setting-awdl",
    section: "devices",
    zhLabel: "Apple 点对点直连 (AWDL)",
    enLabel: "Apple P2P (AWDL)",
    keywords: "awdl p2p mac 直连",
  },
  {
    id: "setting-manual-ip",
    section: "devices",
    zhLabel: "手动 IP 连接",
    enLabel: "Connect by IP",
    keywords: "ip tailscale vlan 手动",
  },
  {
    id: "setting-trigger",
    section: "crossing",
    zhLabel: "边缘切屏触发方式（滑过边缘 / 按住修饰键）",
    enLabel: "Crossing Trigger (Edge Push / Hold Modifier)",
    keywords: "切屏 穿越 阻力 修饰键 push modifier",
  },
  {
    id: "setting-game-mode",
    section: "crossing",
    zhLabel: "全屏应用保护（游戏模式）",
    enLabel: "Fullscreen Protection",
    keywords: "游戏 全屏 防误触 game fullscreen",
  },
  {
    id: "setting-dead-corner",
    section: "crossing",
    zhLabel: "屏幕角落死区",
    enLabel: "Corner Dead Zone",
    keywords: "死角 角落 corner dead",
  },
  {
    id: "setting-clipboard-sync",
    section: "clipboard",
    zhLabel: "剪贴板跨机同步与大小上限",
    enLabel: "Clipboard Sync & Size Limit",
    keywords: "剪贴板 复制 粘贴 同步 clipboard sync size",
  },
  {
    id: "setting-clipboard-history",
    section: "clipboard",
    zhLabel: "剪贴板历史、自动粘贴与清理",
    enLabel: "Clipboard History, Auto-Paste & Storage",
    keywords: "剪贴板 历史 记录 自动粘贴 保留 清空 clipboard history paste persist clear",
  },
  {
    id: "setting-clipboard-hotkey",
    section: "clipboard",
    zhLabel: "呼出剪贴板历史快捷键",
    enLabel: "Clipboard History Shortcut",
    keywords: "剪贴板 快捷键 热键 浮窗 clipboard hotkey shortcut popup",
  },
  {
    id: "setting-clipboard-privacy",
    section: "clipboard",
    zhLabel: "剪贴板隐私保护与忽略应用",
    enLabel: "Clipboard Privacy & Ignored Apps",
    keywords: "剪贴板 隐私 密码 忽略 应用 1password bitwarden clipboard privacy ignore",
  },
  {
    id: "setting-file-save-dir",
    section: "crossing",
    zhLabel: "接收文件默认保存目录（全局）",
    enLabel: "Incoming File Save Folder (Global)",
    keywords: "文件 保存 目录 下载 folder download file",
  },
  {
    id: "setting-screen-lock",
    section: "crossing",
    zhLabel: "同步锁屏 / 大小写锁定灯",
    enLabel: "Screen Lock & Lock Keys Sync",
    keywords: "锁屏 大小写 numlock capslock lock screen",
  },
  {
    id: "setting-modifiers",
    section: "keyboard",
    zhLabel: "跨系统修饰键映射",
    enLabel: "Modifier Key Mapping",
    keywords: "修饰键 cmd option alt win ctrl 映射",
  },
  {
    id: "setting-quick-rules",
    section: "keyboard",
    zhLabel: "常用跨系统快捷键（CapsLock / ⌘Q / Alt+Tab）",
    enLabel: "Quick Cross-OS Shortcuts",
    keywords: "输入法 capslock ime cmd+q alt+tab",
  },
  {
    id: "setting-shortcuts",
    section: "keyboard",
    zhLabel: "全局热键（录制）",
    enLabel: "Global Hotkeys",
    keywords: "热键 快捷键 录制 pause switch lock hotkey",
  },
  {
    id: "setting-pointer-speed",
    section: "pointer",
    zhLabel: "指针移动速度",
    enLabel: "Pointer Speed",
    keywords: "指针 光标 移动 速度 灵敏度 倍率 cursor pointer speed sensitivity",
  },
  {
    id: "setting-scroll",
    section: "pointer",
    zhLabel: "滚轮、触控板与多指手势",
    enLabel: "Scroll & Trackpad Gestures",
    keywords: "滚轮 自然滚动 触控板 手势 gesture scroll trackpad",
  },
  {
    id: "setting-pointer-ergo",
    section: "pointer",
    zhLabel: "自动匹配指针速度与摇晃找回指针",
    enLabel: "Auto-Match Pointer Speed & Shake to Recall",
    keywords: "指针 速度 自动 缩放 摇晃 找回 shake speed scale",
  },
  {
    id: "setting-activity",
    section: "logs",
    zhLabel: "运行日志与实时输入监视",
    enLabel: "Activity Logs & Live Input Inspector",
    keywords: "日志 过滤 聚合 可视化 实时 按键 鼠标 log visualizer telemetry",
  },
  {
    id: "setting-permissions",
    section: "general",
    zhLabel: "系统权限与引擎状态",
    enLabel: "System Permissions",
    keywords: "权限 辅助功能 输入监控 uac accessibility",
  },
  {
    id: "setting-autostart",
    section: "general",
    zhLabel: "开机自启与后台服务",
    enLabel: "Auto-Start & Service",
    keywords: "开机 自启 托盘 重启 停止 autostart tray",
  },
  {
    id: "setting-maintenance",
    section: "general",
    zhLabel: "数据清理、重置与卸载",
    enLabel: "Reset, Clear Data & Uninstall",
    keywords: "重置 清理 卸载 配置目录 删除数据 reset clear uninstall factory",
  },
];

function detectInitialTheme(): ThemePref {
  if (typeof window === "undefined") return "auto";
  const saved = window.localStorage.getItem("rimless-theme");
  if (saved === "light" || saved === "dark" || saved === "auto") return saved;
  return "auto";
}

function detectInitialOs(): OsKind {
  if (typeof navigator !== "undefined" && /win/i.test(navigator.userAgent)) {
    return "Windows";
  }
  return "MacOS";
}

function createEmptyTauriSnapshot(): DaemonStatusSnapshot {
  const os = detectInitialOs();
  return {
    ...DEMO_SNAPSHOT,
    host_id: "",
    host_name: "",
    os,
    fingerprint: "",
    pair_code: "",
    connected: false,
    capture_active: false,
    accessibility_trusted: os !== "MacOS",
    input_monitoring_trusted: os !== "MacOS",
    secure_input_active: false,
    gesture_mode: "off",
    uptime_secs: 0,
    udp_datagrams_sent: 0,
    udp_datagrams_received: 0,
    udp_replay_drops: 0,
    udp_auth_failures: 0,
    peers: [],
    known_peers: [],
    pending_peers: [],
    displays: [],
    peer_overrides: {},
    peer_directions: {},
    manual_peers: [],
    auto_file_peers: [],
    auto_accept_file_peers: [],
    pending_incoming_files: [],
    recent_transfers: [],
    manual_dial_issue: null,
    last_heartbeat_rtt_us: null,
    active_target_host_id: null,
    active_source_host_id: null,
    control_state: "local",
  };
}

export const App: React.FC = () => {
  const inTauri = useMemo(() => isTauriRuntime(), []);
  const [snapshot, setSnapshot] = useState<DaemonStatusSnapshot>(() =>
    inTauri ? createEmptyTauriSnapshot() : DEMO_SNAPSHOT
  );
  const [{ link: daemonLink }, setDaemonStatus] = useState<DaemonStatus>({
    link: inTauri ? "unknown" : "online", failures: 0,
  });
  const daemonOnline = daemonLink === "online";
  const daemonOffline = daemonLink === "offline";
  const statusGeneration = useRef(0);
  const inFlightMutationsRef = useRef(0);
  const reconcileMutations = useRef(false);
  const statusRefreshInFlightRef = useRef(false);
  const statusRefreshQueuedRef = useRef(false);
  const [autoCheck, setAutoCheck] = useState(() => localStorage.getItem("rimless-auto-check") === "1");
  const [newRelease, setNewRelease] = useState<string | null>(null);
  useEffect(() => {
    if (!inTauri || !autoCheck) return;
    let active = true;
    const check = async () => {
      try {
        const platform = await releasePlatform();
        if (!active || !platform) return;
        const tag = await checkUpdates(appVersion, platform);
        if (active) setNewRelease(tag);
      } catch {
        // A failed optional check must not interrupt settings or daemon polling.
      }
    };
    check();
    const timer = window.setInterval(check, 24 * 60 * 60 * 1000);
    return () => {
      active = false;
      window.clearInterval(timer);
    };
  }, [autoCheck, inTauri]);
  const [section, setSection] = useState<NavSection>("devices");
  const [inputScope, setInputScope] = useState<string>("global");
  const mainScrollRef = useRef<HTMLElement | null>(null);
  useEffect(() => {
    mainScrollRef.current?.scrollTo({ top: 0 });
  }, [section]);
  const [locale, setLocale] = useState<Locale>(detectInitialLocale);
  const [theme, setTheme] = useState<ThemePref>(detectInitialTheme);
  const uiHydratedRef = useRef(false);
  const [isDark, setIsDark] = useState<boolean>(() => {
    if (typeof window === "undefined") return false;
    const saved = detectInitialTheme();
    return saved === "dark" || (saved === "auto" && window.matchMedia("(prefers-color-scheme: dark)").matches);
  });
  const [autostartEnabled, setAutostartEnabled] = useState<boolean | null>(inTauri ? null : false);
  const [autostartBusy, setAutostartBusy] = useState(false);
  const [toast, setToast] = useState<{
    message: string;
    action?: { label: string; onClick: () => void };
  } | null>(null);
  const toastTimerRef = useRef<number | null>(null);
  const [searchQuery, setSearchQuery] = useState("");
  const [highlightId, setHighlightId] = useState<string | null>(null);

  const t = COPY[locale];

  useEffect(() => {
    if (!inTauri) return;
    let cancelled = false;
    void getAutostartStatus()
      .then((enabled) => {
        if (!cancelled) setAutostartEnabled(enabled);
      })
      .catch(() => {
        if (!cancelled) setAutostartEnabled(false);
      });
    return () => {
      cancelled = true;
    };
  }, [inTauri]);

  useEffect(() => {
    window.localStorage.setItem("rimless-theme", theme);
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      const dark = theme === "dark" || (theme === "auto" && mq.matches);
      document.documentElement.classList.toggle("dark", dark);
      setIsDark(dark);
    };
    apply();
    mq.addEventListener("change", apply);
    return () => mq.removeEventListener("change", apply);
  }, [theme]);

  useEffect(() => {
    window.localStorage.setItem("rimless-locale", locale);
    document.documentElement.lang = locale === "zh" ? "zh-CN" : "en";
    if (inTauri) void setTrayLocale(locale).catch(console.error);
  }, [inTauri, locale]);

  useEffect(() => {
    if (!inTauri || !daemonOnline || uiHydratedRef.current || !snapshot.ui) return;
    uiHydratedRef.current = true;
    const ui = snapshot.ui;
    const daemonHasCustom =
      ui.locale != null || ui.theme !== "auto" || ui.check_updates;
    if (daemonHasCustom) {
      if (ui.locale === "zh" || ui.locale === "en") setLocale(ui.locale);
      if (ui.theme === "auto" || ui.theme === "light" || ui.theme === "dark") {
        setTheme(ui.theme);
      }
      setAutoCheck(ui.check_updates);
      window.localStorage.setItem("rimless-auto-check", ui.check_updates ? "1" : "0");
    } else {
      // Promote any pre-v1 WebView localStorage preferences into config.json once.
      const savedLocale = window.localStorage.getItem("rimless-locale");
      const savedTheme = window.localStorage.getItem("rimless-theme");
      const savedCheck = window.localStorage.getItem("rimless-auto-check") === "1";
      const patch: { locale?: string; theme?: string; checkUpdates?: boolean } = {};
      if (savedLocale === "zh" || savedLocale === "en") patch.locale = savedLocale;
      if (savedTheme === "light" || savedTheme === "dark") patch.theme = savedTheme;
      if (savedCheck) patch.checkUpdates = true;
      if (Object.keys(patch).length > 0) {
        void setUiPrefs(patch).catch(console.error);
      }
    }
  }, [daemonOnline, inTauri, snapshot.ui]);

  const showToast = useCallback(
    (msg: string, action?: { label: string; onClick: () => void }) => {
      if (toastTimerRef.current != null) {
        window.clearTimeout(toastTimerRef.current);
      }
      const next = { message: msg, action };
      setToast(next);
      toastTimerRef.current = window.setTimeout(() => {
        setToast((cur) => (cur === next ? null : cur));
      }, action ? 5500 : 2200);
    },
    []
  );

  const refresh = useCallback(async () => {
    if (!inTauri) return;
    if (inFlightMutationsRef.current > 0) {
      reconcileMutations.current = true;
      return;
    }
    if (statusRefreshInFlightRef.current) {
      // Queue one immediate follow-up refresh so rollback/post-restart sync is never dropped.
      statusRefreshQueuedRef.current = true;
      return;
    }
    statusRefreshInFlightRef.current = true;
    statusRefreshQueuedRef.current = false;
    const generation = statusGeneration.current;
    try {
      let snapshot: DaemonStatusSnapshot | null = null;
      let lastError: unknown = null;
      for (let attempt = 0; attempt < 2; attempt++) {
        try {
          const reply = await fetchStatus();
          if (reply.snapshot) {
            snapshot = reply.snapshot;
            lastError = null;
            break;
          }
          lastError = new Error("status reply missing snapshot");
        } catch (err) {
          lastError = err;
        }
        if (attempt === 0) {
          await new Promise((resolve) => window.setTimeout(resolve, 120));
        }
      }
      if (generation !== statusGeneration.current) return;
      if (!snapshot) {
        console.warn("Rimless status poll failed", lastError);
        setDaemonStatus(failedPoll);
        return;
      }
      setSnapshot(snapshot);
      setDaemonStatus({ link: "online", failures: 0 });
    } finally {
      statusRefreshInFlightRef.current = false;
      if (statusRefreshQueuedRef.current) {
        statusRefreshQueuedRef.current = false;
        window.setTimeout(() => {
          void refresh();
        }, 0);
      }
    }
  }, [inTauri]);

  useEffect(() => {
    void refresh();
    if (!inTauri) return;
    const retry = window.setTimeout(() => void refresh(), 250);
    let unlisten: (() => void) | null = null;
    let unlistenSection: (() => void) | null = null;
    let cancelled = false;
    void listen<DaemonStatusSnapshot | null>("daemon-status", (event) => {
      if (cancelled || inFlightMutationsRef.current > 0 || statusRefreshInFlightRef.current) return;
      if (event.payload) {
        setSnapshot(event.payload);
        setDaemonStatus({ link: "online", failures: 0 });
      } else {
        setDaemonStatus(failedPoll);
      }
    }).then((fn) => {
      if (cancelled) fn();
      else unlisten = fn;
    });
    void listen<NavSection>("open-section", (event) => {
      if (!cancelled && event.payload) {
        setSection(event.payload);
        void refresh();
      }
    }).then((fn) => {
      if (cancelled) fn();
      else unlistenSection = fn;
    });
    return () => {
      cancelled = true;
      window.clearTimeout(retry);
      unlisten?.();
      unlistenSection?.();
    };
  }, [inTauri, refresh]);

  // Suppress the default browser/WebView context menu ("Reload") everywhere except
  // editable fields or active text selections so right-clicking UI controls feels native.
  useEffect(() => {
    const onContextMenu = (e: MouseEvent) => {
      const el = e.target as HTMLElement | null;
      const isEditable = Boolean(
        el &&
          (el.tagName === "INPUT" ||
            el.tagName === "TEXTAREA" ||
            el.isContentEditable ||
            el.closest("input, textarea, [contenteditable='true']"))
      );
      const hasSelection = Boolean(window.getSelection()?.toString().trim());
      if (!isEditable && !hasSelection) {
        e.preventDefault();
      }
    };
    window.addEventListener("contextmenu", onContextMenu);
    return () => window.removeEventListener("contextmenu", onContextMenu);
  }, []);

  const jumpToSetting = (targetSection: NavSection, elementId: string) => {
    if (elementId === "setting-shortcuts" || elementId === "setting-pointer-ergo") {
      setInputScope("global");
    }
    setSection(targetSection);
    setSearchQuery("");
    setHighlightId(elementId);
    window.setTimeout(() => {
      const el = document.getElementById(elementId);
      if (el) el.scrollIntoView({ behavior: "smooth", block: "center" });
    }, 60);
    window.setTimeout(() => {
      setHighlightId((cur) => (cur === elementId ? null : cur));
    }, 1800);
  };

  const searchResults = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) return [];
    return SEARCH_INDEX.filter((item) => {
      if (item.id === "setting-awdl" && snapshot.os !== "MacOS") return false;
      return (
        item.zhLabel.toLowerCase().includes(q) ||
        item.enLabel.toLowerCase().includes(q) ||
        item.keywords.toLowerCase().includes(q)
      );
    }).slice(0, 7);
  }, [searchQuery, snapshot.os]);

  const hostMeta = useMemo(() => {
    const map: Record<string, { name: string; os: OsKind; colorIndex: number }> = {
      [snapshot.host_id]: { name: snapshot.host_name, os: snapshot.os, colorIndex: 0 },
    };
    snapshot.peers.forEach((p, idx) => {
      map[p.host_id] = { name: p.host_name, os: p.os, colorIndex: idx + 1 };
    });
    (snapshot.known_peers ?? []).forEach((p, idx) => {
      if (!map[p.host_id]) {
        map[p.host_id] = { name: p.host_name, os: p.os, colorIndex: idx + 1 };
      }
    });
    return map;
  }, [snapshot]);

  const activeHostId =
    snapshot.control_state === "receiving"
      ? null
      : snapshot.active_target_host_id ?? snapshot.host_id;

  const runDaemonAction = useCallback(
    async (
      rpc: () => Promise<CommandReply>,
      opts?: {
        optimistic?: (prev: DaemonStatusSnapshot) => DaemonStatusSnapshot;
        demo?: (prev: DaemonStatusSnapshot) => DaemonStatusSnapshot;
        toast?: string | ((res: CommandReply) => string | undefined);
        rollbackOnError?: boolean;
        ensureDaemon?: boolean;
        refreshAfterMs?: number;
      }
    ): Promise<boolean> => {
      statusGeneration.current++;
      if (opts?.optimistic) setSnapshot(opts.optimistic);
      if (!inTauri) {
        if (opts?.demo) setSnapshot(opts.demo);
        const msg = typeof opts?.toast === "function" ? opts.toast({}) : opts?.toast;
        if (msg) showToast(msg);
        return true;
      }
      if (inFlightMutationsRef.current > 0) reconcileMutations.current = true;
      inFlightMutationsRef.current++;
      try {
        if (opts?.ensureDaemon && !daemonOnline) {
          await startMeshDaemon();
          setDaemonStatus({ link: "online", failures: 0 });
        }
        const res = await rpc();
        if (res.cancelled) return false;
        statusGeneration.current++;
        if (res.snapshot && !reconcileMutations.current) setSnapshot(res.snapshot);
        const msg = typeof opts?.toast === "function" ? opts.toast(res) : opts?.toast;
        if (msg) showToast(msg);
        if (opts?.refreshAfterMs) window.setTimeout(() => void refresh(), opts.refreshAfterMs);
        return true;
      } catch (err) {
        showToast(String(err));
        if (opts?.rollbackOnError ?? Boolean(opts?.optimistic)) void refresh();
        return false;
      } finally {
        inFlightMutationsRef.current--;
        if (inFlightMutationsRef.current === 0 && reconcileMutations.current) {
          reconcileMutations.current = false;
          void refresh();
        }
      }
    },
    [inTauri, daemonOnline, refresh, showToast]
  );

  const handleCommitBatchOrigins = (
    updates: Array<{ hostId: string; displayId: string; xMm: number; yMm: number }>
  ) =>
    runDaemonAction(
      () =>
        setDisplayOrigins(
          updates.map((u) => ({
            host_id: u.hostId,
            display_id: u.displayId,
            origin_mm: { x: u.xMm, y: u.yMm },
          }))
        ),
      {
        demo: (prev) => ({
          ...prev,
          displays: prev.displays.map((d) => {
            const hit = updates.find((u) => u.hostId === d.host_id && u.displayId === d.display_id);
            return hit ? { ...d, canvas_origin_mm: { x: hit.xMm, y: hit.yMm } } : d;
          }),
        }),
        toast: t.displays.savedToast,
        rollbackOnError: true,
      }
    );

  const handleResetLayout = () =>
    runDaemonAction(() => resetLayout(), {
      demo: () => DEMO_SNAPSHOT,
      toast: t.displays.resetToast,
    });

  const handlePause = () => {
    const paused = !snapshot.paused;
    return runDaemonAction(() => setPaused(paused), {
      demo: (prev) => ({ ...prev, paused }),
    });
  };

  const handleIncomingFileSharing = (hostId: string, enabled: boolean) =>
    runDaemonAction(() => setIncomingFileSharing(hostId, enabled), {
      demo: (prev) => {
        const peers = new Set(prev.auto_accept_file_peers);
        if (enabled) peers.add(hostId);
        else peers.delete(hostId);
        return { ...prev, auto_accept_file_peers: [...peers] };
      },
    });

  const dropPendingFile = (peerHostId: string, transferId: number) => (prev: DaemonStatusSnapshot) => ({
    ...prev,
    pending_incoming_files: (prev.pending_incoming_files ?? []).filter(
      (f) => !(f.peer_host_id === peerHostId && f.transfer_id === transferId)
    ),
  });

  const handleAcceptIncomingFile = (peerHostId: string, transferId: number) =>
    runDaemonAction(() => acceptIncomingFile(peerHostId, transferId), {
      demo: dropPendingFile(peerHostId, transferId),
    });

  const handleRejectIncomingFile = (peerHostId: string, transferId: number) =>
    runDaemonAction(() => rejectIncomingFile(peerHostId, transferId), {
      demo: dropPendingFile(peerHostId, transferId),
    });

  const handleFileSharing = (hostId: string | null, enabled: boolean) =>
    runDaemonAction(() => setFileSharing(hostId, enabled), {
      demo: (prev) => {
        if (hostId === null) {
          return {
            ...prev,
            auto_file_peers: enabled ? prev.peers.map((p) => p.host_id) : [],
          };
        }
        const peers = new Set(prev.auto_file_peers);
        if (enabled) peers.add(hostId);
        else peers.delete(hostId);
        return { ...prev, auto_file_peers: [...peers] };
      },
    });

  const handleSetPeerDirection = (hostId: string, direction: PeerDirection) =>
    runDaemonAction(() => setPeerDirection(hostId, direction), {
      optimistic: (prev) => ({
        ...prev,
        peers: prev.peers.map((p) => (p.host_id === hostId ? { ...p, direction } : p)),
        peer_directions: { ...(prev.peer_directions ?? {}), [hostId]: direction },
      }),
      toast: locale === "zh" ? "已更新控制方向" : "Updated control direction",
    });

  const handleSetPeerDisabled = (hostId: string, disabled: boolean) =>
    runDaemonAction(() => setPeerDisabled(hostId, disabled), {
      demo: (prev) => ({
        ...prev,
        peers: disabled ? prev.peers.filter((p) => p.host_id !== hostId) : prev.peers,
        known_peers: (prev.known_peers ?? []).map((k) =>
          k.host_id === hostId ? { ...k, disabled, presence: disabled ? "paused" : "offline" } : k
        ),
      }),
      toast: disabled
        ? locale === "zh"
          ? "已暂停该设备（保留认证信任，可随时恢复）"
          : "Device paused (trust preserved)"
        : locale === "zh"
        ? "已恢复该设备，正在重连…"
        : "Device resumed, reconnecting…",
    });

  const handleSetPeerInputOverride = (hostId: string, override: PeerInputOverride | null) =>
    runDaemonAction(() => setPeerInputOverride(hostId, override), {
      optimistic: (prev) => {
        const nextOverrides = { ...(prev.peer_overrides ?? {}) };
        if (override) nextOverrides[hostId] = override;
        else delete nextOverrides[hostId];
        return {
          ...prev,
          peer_overrides: nextOverrides,
          peers: prev.peers.map((p) =>
            p.host_id === hostId ? { ...p, has_input_override: Boolean(override) } : p
          ),
        };
      },
    });

  const handleSwitchHost = (targetHostId?: string | null) => {
    if (snapshot.paused) {
      showToast(locale === "zh" ? "请先恢复共享" : "Resume sharing first");
      return;
    }
    void runDaemonAction(() => switchHost(targetHostId), {
      demo: (prev) => {
        const nextTarget =
          targetHostId === prev.host_id ? null : targetHostId ?? prev.peers[0]?.host_id ?? null;
        return {
          ...prev,
          active_target_host_id: nextTarget,
          control_state: nextTarget ? "sending" : "local",
        };
      },
    });
  };

  const handleToggleLock = () =>
    runDaemonAction(() => setCursorLock(null), {
      demo: (prev) => ({ ...prev, cursor_locked: !prev.cursor_locked }),
    });

  const handleUpdateSafety = (opts: SafetyPatch): Promise<boolean> =>
    runDaemonAction(() => setSafety(opts), {
      optimistic: (prev) => ({
        ...prev,
        edge_push_px: opts.edgePushPx ?? prev.edge_push_px,
        dead_corner_mm: opts.deadCornerMm ?? prev.dead_corner_mm,
        crossing_modifier: opts.crossingModifier ?? prev.crossing_modifier,
        shake_to_recall: opts.shakeToRecall ?? prev.shake_to_recall,
        prevent_fullscreen_crossing:
          opts.preventFullscreenCrossing ?? prev.prevent_fullscreen_crossing,
        normalize_pointer_speed: opts.normalizePointerSpeed ?? prev.normalize_pointer_speed,
        pointer_speed: opts.pointerSpeed ?? prev.pointer_speed,
        clipboard_mode: opts.clipboardMode ?? prev.clipboard_mode,
        clipboard_max_mb: opts.clipboardMaxMb ?? prev.clipboard_max_mb,
        sync_lock_keys: opts.syncLockKeys ?? prev.sync_lock_keys,
        sync_screen_lock: opts.syncScreenLock ?? prev.sync_screen_lock,
        start_minimized: opts.startMinimized ?? prev.start_minimized,
        ...(opts.fileSaveDir != null
          ? {
              file_save_dir: opts.fileSaveDir || prev.file_save_dir,
              file_save_dir_custom: Boolean(opts.fileSaveDir),
            }
          : {}),
      }),
    });

  const hotkeysRef = useRef<HotkeysConfig>(DEFAULT_HOTKEYS);
  useEffect(() => {
    if (snapshot.hotkeys) hotkeysRef.current = snapshot.hotkeys;
  }, [snapshot.hotkeys]);

  const handleUpdateHotkeys = useCallback(
    async (patch: Partial<HotkeysConfig>) => {
      const nextHotkeys: HotkeysConfig = { ...hotkeysRef.current, ...patch };
      hotkeysRef.current = nextHotkeys;
      await runDaemonAction(() => setHotkeys(nextHotkeys), {
        optimistic: (prev) => ({ ...prev, hotkeys: nextHotkeys }),
      });
    },
    [runDaemonAction]
  );

  const handleUpdateClipboardHistoryConfig = useCallback(
    (next: ClipboardHistoryConfig) => {
      void runDaemonAction(() => setClipboardHistoryConfig(next), {
        optimistic: (prev) => ({ ...prev, clipboard_history: next }),
      });
    },
    [runDaemonAction]
  );

  const handleClearClipboardHistory = useCallback(
    (includePinned: boolean): Promise<boolean> =>
      runDaemonAction(() => clearClipboardHistory(includePinned), {
        toast: includePinned
          ? locale === "zh"
            ? "已清空全部剪贴板历史"
            : "Cleared all clipboard history"
          : locale === "zh"
          ? "已清空非置顶剪贴板历史"
          : "Cleared unpinned clipboard history",
      }),
    [locale, runDaemonAction]
  );

  const handleUpdateScroll = (mouseWheel: ScrollProfile, trackpad: ScrollProfile) =>
    runDaemonAction(() => setScrollProfiles(mouseWheel, trackpad), {
      optimistic: (prev) => ({
        ...prev,
        mouse_wheel_scroll: mouseWheel,
        trackpad_scroll: trackpad,
      }),
    });

  const handleGestureModeChange = (mode: GestureMode) =>
    runDaemonAction(() => setGestureMode(mode), {
      optimistic: (prev) => ({ ...prev, gesture_mode: mode }),
    });

  const handleUpdateGestureRules = (next: GestureRuleConfig) =>
    runDaemonAction(() => setGestureRules(next), {
      optimistic: (prev) => ({ ...prev, gesture_rules: next }),
    });

  const handleKeyRulesUpdate = (next: KeyRuleConfig, toastMsg?: string) =>
    runDaemonAction(() => setKeyRules(next), {
      optimistic: (prev) => ({ ...prev, key_rules: next }),
      toast: toastMsg,
    });

  const handleToggleAwdl = (enabled: boolean) =>
    runDaemonAction(() => setAwdl(enabled), {
      optimistic: (prev) => ({ ...prev, awdl_enabled: enabled }),
      ensureDaemon: true,
    });

  const handleRefreshDiscovery = () =>
    runDaemonAction(() => refreshDiscovery(), {
      ensureDaemon: true,
      toast: locale === "zh" ? "正在重新扫描局域网设备…" : "Refreshing nearby devices…",
      refreshAfterMs: 500,
    });

  const handleSavePairCode = (code: string) =>
    runDaemonAction(() => setPairCode(code), {
      demo: (prev) => ({ ...prev, pair_code: code }),
      ensureDaemon: true,
      toast:
        locale === "zh"
          ? "配对码已热更新（已信任设备不受影响）"
          : "Pairing code updated (trusted links stay connected)",
    });

  const handleSetDeviceName = (hostId: string | null, displayName: string) =>
    runDaemonAction(() => setDeviceName(hostId, displayName), {
      demo: (prev) =>
        hostId === null
          ? { ...prev, host_name: displayName || prev.host_name }
          : {
              ...prev,
              peers: prev.peers.map((p) =>
                p.host_id === hostId ? { ...p, host_name: displayName || p.host_name } : p
              ),
              known_peers: (prev.known_peers ?? []).map((p) =>
                p.host_id === hostId ? { ...p, host_name: displayName || p.host_name } : p
              ),
            },
      toast: locale === "zh" ? "已更新设备名称" : "Updated device name",
    });

  const handleConnectPeer = (
    addr: string,
    pairCode?: string | null,
    hostId?: string | null,
    label?: string
  ) =>
    runDaemonAction(() => connectPeer(addr, pairCode, hostId), {
      optimistic: (prev) => ({ ...prev, manual_dial_issue: null }),
      demo: (prev) => ({
        ...prev,
        manual_peers: addr ? [...(prev.manual_peers ?? []), addr] : prev.manual_peers,
      }),
      toast: locale === "zh" ? `正在连接 ${label || addr}…` : `Connecting to ${label || addr}…`,
      rollbackOnError: false,
      refreshAfterMs: 350,
    });

  const handleRemoveDirectAddr = (addr: string) =>
    runDaemonAction(() => removeDirectAddr(addr), {
      demo: (prev) => ({
        ...prev,
        manual_peers: (prev.manual_peers ?? []).filter((a) => a !== addr),
      }),
      toast: locale === "zh" ? `已删除地址 ${addr}` : `Removed ${addr}`,
    });

  const handleStartDaemon = async () => {
    if (!inTauri) {
      setDaemonStatus({ link: "online", failures: 0 });
      return;
    }
    const wasOnline = daemonOnline;
    let stopped = false;
    statusGeneration.current++;
    try {
      if (wasOnline) {
        await stopMeshDaemon();
        stopped = true;
      }
      await startMeshDaemon();
      statusGeneration.current++;
      setDaemonStatus({ link: "online", failures: 0 });
      showToast(
        wasOnline
          ? locale === "zh"
            ? "后台服务已重启"
            : "Service restarted"
          : locale === "zh"
          ? "后台服务已启动"
          : "Service started"
      );
      void refresh();
    } catch (err) {
      if (stopped) {
        setDaemonStatus({ link: "offline", failures: 0 });
      }
      showToast(String(err));
    }
  };

  const handleStopDaemon = async () => {
    if (!inTauri) {
      setDaemonStatus({ link: "offline", failures: 0 });
      return;
    }
    try {
      await stopMeshDaemon();
      statusGeneration.current++;
      setDaemonStatus({ link: "offline", failures: 0 });
      showToast(locale === "zh" ? "后台服务已停止" : "Service stopped");
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleRequestAccessibility = async () => {
    if (!inTauri) return;
    try {
      showToast(await requestAccessibility());
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleOpenInputMonitoring = async () => {
    if (!inTauri) return;
    try {
      showToast(await openInputMonitoringSettings());
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleOpenScreenCapture = async () => {
    if (!inTauri) return;
    try {
      showToast(await openScreenCaptureSettings());
      window.setTimeout(() => void refresh(), 800);
    } catch (err) {
      showToast(String(err));
    }
  };

  const handleSetContextPullPermission = (hostId: string, enabled: boolean) =>
    runDaemonAction(() => setContextPullPermission(hostId, enabled), {
      demo: (prev) => {
        const peers = new Set(prev.context_pull_peers ?? []);
        if (enabled) peers.add(hostId);
        else peers.delete(hostId);
        return { ...prev, context_pull_peers: [...peers] };
      },
    });

  const handlePullRemoteContext = async (
    targetHostId: string,
    scope: "active-window" | "display" = "active-window"
  ) => {
    const isDisplay = scope === "display";
    if (!inTauri) {
      showToast(
        locale === "zh"
          ? isDisplay
            ? "预览模式：已抓取对方整屏并写入剪贴板"
            : "预览模式：已抓取对方窗口并写入剪贴板"
          : isDisplay
          ? "Preview: grabbed remote screen to clipboard"
          : "Preview: grabbed remote window to clipboard"
      );
      return;
    }
    try {
      const res = await pullRemoteContext(targetHostId, {
        scope: isDisplay ? { display: { display_id: null } } : "active-window",
        maxWidth: null,
        copyToClipboard: true,
      });
      const pull = res.context_pull;
      if (pull) {
        const label = isDisplay
          ? locale === "zh"
            ? "整屏"
            : "Full screen"
          : pull.app_id || pull.peer_host_name;
        const dims = pull.image_dims ? ` ${pull.image_dims[0]}×${pull.image_dims[1]}` : "";
        const savedPath = pull.saved_path;
        showToast(
          locale === "zh"
            ? `已抓取 ${pull.peer_host_name}（${label}${dims}）并写入剪贴板`
            : `Grabbed ${pull.peer_host_name} (${label}${dims}) to clipboard`,
          savedPath
            ? {
                label: locale === "zh" ? "查看大图" : "Preview",
                onClick: () => {
                  setToast(null);
                  void openClipboardImage(savedPath);
                },
              }
            : undefined
        );
      } else {
        showToast(
          res.message ||
            (locale === "zh"
              ? isDisplay
                ? "已抓取对方整屏"
                : "已抓取对方窗口"
              : isDisplay
              ? "Grabbed remote screen"
              : "Grabbed remote window")
        );
      }
    } catch (err) {
      const msg = String(err);
      if (msg.includes("context_pull_denied:unsupported_peer_version")) {
        showToast(
          locale === "zh"
            ? "对方版本较旧（兼容模式），升级到最新版本后即可使用按需抓窗"
            : "Remote device is running an older protocol version; update it to enable Window Grab"
        );
      } else if (msg.includes("context_pull_denied:unauthorized")) {
        showToast(
          locale === "zh"
            ? "对方尚未授权：请在对方「设备连接」中开启“允许按需抓取窗口”"
            : "Not authorized: enable 'Allow on-demand window grab' on the remote device"
        );
      } else if (msg.includes("context_pull_denied:permission_missing")) {
        showToast(
          locale === "zh"
            ? "对方未授予系统录屏权限（macOS 可在对方设置页按需授权）"
            : "Remote macOS host has not granted Screen Recording permission"
        );
      } else if (msg.includes("context_pull_denied:screen_locked")) {
        showToast(locale === "zh" ? "对方已锁屏，已自动拒绝抓窗" : "Remote device is locked");
      } else if (msg.includes("context_pull_denied:secure_input")) {
        showToast(locale === "zh" ? "对方正在密码安全输入，已自动拒绝抓窗" : "Blocked: remote Secure Input active");
      } else if (msg.includes("context_pull_denied:ignored_app")) {
        showToast(locale === "zh" ? "对方前台位于隐私忽略应用，已自动拒绝抓窗" : "Blocked: remote foreground app is ignored");
      } else {
        showToast(msg);
      }
    }
  };

  const handleRestartElevated = async () => {
    if (!inTauri) {
      showToast(locale === "zh" ? "预览模式无法提权重启" : "Elevation unavailable in preview mode");
      return;
    }
    setAutostartBusy(true);
    try {
      const msg = await restartDaemonElevated();
      showToast(
        msg ||
          (locale === "zh"
            ? "已以管理员权限重启引擎"
            : "Restarted engine with Administrator privileges")
      );
      window.setTimeout(refresh, 800);
    } catch (err) {
      showToast(String(err));
      window.setTimeout(refresh, 800);
    } finally {
      setAutostartBusy(false);
    }
  };

  const handleInstallAutostart = async () => {
    if (!inTauri) {
      setAutostartEnabled(true);
      return;
    }
    setAutostartBusy(true);
    try {
      const msg = await installAutostart();
      setAutostartEnabled(true);
      showToast(msg || (locale === "zh" ? "已开启开机自启" : "Auto-start enabled"));
      window.setTimeout(refresh, 1000);
    } catch (err) {
      showToast(String(err));
    } finally {
      setAutostartBusy(false);
    }
  };

  const handleUninstallAutostart = async () => {
    if (!inTauri) {
      setAutostartEnabled(false);
      return;
    }
    setAutostartBusy(true);
    try {
      const msg = await uninstallAutostart();
      setAutostartEnabled(false);
      showToast(msg || (locale === "zh" ? "已取消开机自启" : "Auto-start disabled"));
    } catch (err) {
      showToast(String(err));
    } finally {
      setAutostartBusy(false);
    }
  };

  const handleToggleAutostart = async (enabled: boolean) => {
    if (enabled) {
      await handleInstallAutostart();
    } else {
      await handleUninstallAutostart();
    }
  };

  const dropPendingPeer = (hostId: string) => (prev: DaemonStatusSnapshot) => ({
    ...prev,
    pending_peers: (prev.pending_peers ?? []).filter((p) => p.host_id !== hostId),
  });

  const handleApprovePeer = (hostId: string) =>
    runDaemonAction(() => approvePeer(hostId), {
      demo: dropPendingPeer(hostId),
      toast: t.devices.approvedToast,
    });

  const handleRejectPeer = (hostId: string) =>
    runDaemonAction(() => rejectPeer(hostId), {
      demo: dropPendingPeer(hostId),
      toast: t.devices.rejectedToast,
    });

  const handleRevokePeer = (hostId: string) =>
    runDaemonAction(() => revokePeer(hostId), {
      demo: (prev) => ({ ...prev, peers: prev.peers.filter((p) => p.host_id !== hostId) }),
      toast: t.devices.revokedToast,
    });

  const handlePickAndSendFile = async (targetHostId: string) => {
    if (snapshot.paused) {
      showToast(locale === "zh" ? "请先恢复共享" : "Resume sharing first");
      return;
    }
    await runDaemonAction(() => pickAndSendFile(targetHostId), {
      toast: (res) => res.message || t.devices.fileSentToast,
    });
  };

  const handlePickFileSaveDir = async () => {
    await runDaemonAction(() => pickFileSaveDir(), {
      toast: inTauri
        ? locale === "zh"
          ? "已更新文件保存目录"
          : "Updated download folder"
        : locale === "zh"
        ? "预览模式：将打开系统文件夹选择器"
        : "Preview: opens folder picker",
    });
  };

  const handleResetFileSaveDir = async () => {
    const ok = await handleUpdateSafety({ fileSaveDir: "" });
    if (ok) {
      showToast(locale === "zh" ? "已恢复默认下载目录" : "Reset to default Downloads folder");
    }
  };

  const handleFetchLogs = useCallback(
    async (sinceSeq = 0) => {
      if (!inTauri) return [];
      try {
        const res = await fetchLogs(sinceSeq, 500);
        return res.logs ?? [];
      } catch {
        return null;
      }
    },
    [inTauri]
  );

  const handleClearLogs = useCallback(async (): Promise<boolean> => {
    if (!inTauri) return true;
    try {
      await clearLogs();
      return true;
    } catch (err) {
      showToast(String(err));
      return false;
    }
  }, [inTauri, showToast]);

  const handleFetchInputActivity = useCallback(
    async (sinceSeq: number, enableCapture: boolean) => {
      if (!inTauri) return [];
      try {
        const res = await fetchInputActivity(sinceSeq, 160, enableCapture);
        return res.activity ?? [];
      } catch {
        return [];
      }
    },
    [inTauri]
  );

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

  const handleOpenConfigDir = useCallback(async () => {
    if (!inTauri) {
      showToast(locale === "zh" ? "预览模式：将打开本机配置目录" : "Preview: opens config folder");
      return;
    }
    try {
      await openConfigDir();
    } catch (err) {
      showToast(String(err));
    }
  }, [inTauri, locale, showToast]);

  const handleResetSettings = useCallback(async () => {
    if (!inTauri) {
      setTheme("auto");
      setAutoCheck(false);
      showToast(locale === "zh" ? "已恢复默认设置（保留已配对设备）" : "Settings reset to defaults");
      return;
    }
    try {
      await resetSettings();
      localStorage.removeItem("rimless-theme");
      localStorage.removeItem("rimless-auto-check");
      setTheme("auto");
      setAutoCheck(false);
      setInputScope("global");
      const fresh = await fetchStatus().catch(() => null);
      if (fresh?.snapshot) {
        setSnapshot(fresh.snapshot);
        setDaemonStatus({ link: "online", failures: 0 });
      }
      showToast(
        locale === "zh"
          ? "已恢复默认设置，已配对设备均已保留"
          : "Settings reset to defaults; paired devices kept"
      );
    } catch (err) {
      showToast(String(err));
    }
  }, [inTauri, locale, showToast]);

  const handleResetLocalData = useCallback(async () => {
    if (!inTauri) {
      setTheme("auto");
      setAutoCheck(false);
      showToast(locale === "zh" ? "已重置本机数据并生成新身份" : "Local data reset");
      return;
    }
    try {
      await resetLocalData();
      localStorage.removeItem("rimless-theme");
      localStorage.removeItem("rimless-auto-check");
      localStorage.removeItem("rimless-locale");
      setTheme("auto");
      setAutoCheck(false);
      setInputScope("global");
      const fresh = await fetchStatus().catch(() => null);
      if (fresh?.snapshot) {
        setSnapshot(fresh.snapshot);
        setDaemonStatus({ link: "online", failures: 0 });
      }
      showToast(
        locale === "zh"
          ? "已清空本机数据并生成新设备 ID"
          : "Local data cleared and reinitialized"
      );
    } catch (err) {
      showToast(String(err));
    }
  }, [inTauri, locale, showToast]);

  const handleClearDataAndUninstall = useCallback(async () => {
    if (!inTauri) {
      showToast(
        locale === "zh"
          ? "预览模式：将清理本机数据并卸载应用"
          : "Preview: clears local data and uninstalls Rimless"
      );
      return;
    }
    try {
      localStorage.removeItem("rimless-theme");
      localStorage.removeItem("rimless-auto-check");
      localStorage.removeItem("rimless-locale");
      await clearDataAndUninstall();
      showToast(
        locale === "zh"
          ? "已清理本机数据，正在卸载并退出…"
          : "Local data cleared. Uninstalling and quitting…"
      );
    } catch (err) {
      showToast(String(err));
    }
  }, [inTauri, locale, showToast]);

  const pendingPeers = snapshot.pending_peers ?? [];

  const permissionsOk =
    snapshot.accessibility_trusted &&
    (snapshot.input_monitoring_trusted ?? true) &&
    (snapshot.capture_active ?? true);

  const pendingIncomingFiles = snapshot.pending_incoming_files ?? [];
  const devicesAttentionCount = pendingPeers.length + pendingIncomingFiles.length;

  type NavItemDef = {
    id: NavSection;
    label: string;
    icon: React.ReactNode;
    badge?: string;
    badgeTone?: "amber" | "default";
  };

  const navGroups: Array<{ label: string; items: NavItemDef[] }> = [
    {
      label: t.nav.groupSpace,
      items: [
        {
          id: "devices",
          label: t.nav.devices,
          icon: <Network className="w-4 h-4" />,
          badge:
            devicesAttentionCount > 0
              ? `${devicesAttentionCount}!`
              : snapshot.peers.length > 0
              ? String(snapshot.peers.length)
              : undefined,
          badgeTone: devicesAttentionCount > 0 ? "amber" : "default",
        },
        { id: "displays", label: t.nav.displays, icon: <LayoutGrid className="w-4 h-4" /> },
        { id: "crossing", label: t.nav.crossing, icon: <ArrowLeftRight className="w-4 h-4" /> },
      ],
    },
    {
      label: t.nav.groupInput,
      items: [
        { id: "clipboard", label: t.nav.clipboard, icon: <Clipboard className="w-4 h-4" /> },
        { id: "keyboard", label: t.nav.keyboard, icon: <Keyboard className="w-4 h-4" /> },
        { id: "pointer", label: t.nav.pointer, icon: <MousePointer2 className="w-4 h-4" /> },
      ],
    },
    {
      label: t.nav.groupSystem,
      items: [
        { id: "logs", label: t.nav.logs, icon: <Activity className="w-4 h-4" /> },
        {
          id: "general",
          label: t.nav.general,
          icon: <Settings2 className="w-4 h-4" />,
          badge: inTauri && daemonOnline && !permissionsOk ? "!" : undefined,
          badgeTone: inTauri && daemonOnline && !permissionsOk ? "amber" : "default",
        },
      ],
    },
  ];

  const navItems: NavItemDef[] = navGroups.flatMap((g) => g.items);

  const sectionLabel = (s: NavSection) => navItems.find((n) => n.id === s)?.label ?? "";

  const cycleTheme = () => {
    const next: ThemePref = theme === "auto" ? "light" : theme === "light" ? "dark" : "auto";
    setTheme(next);
    if (inTauri && daemonOnline) {
      void setUiPrefs({ theme: next }).catch(console.error);
    }
  };

  const toggleLocale = () => {
    const next: Locale = locale === "zh" ? "en" : "zh";
    setLocale(next);
    if (inTauri && daemonOnline) {
      void setUiPrefs({ locale: next }).catch(console.error);
    }
  };

  const statusDotClass = daemonOffline
    ? "bg-[var(--red)]"
    : snapshot.paused
    ? "bg-[var(--amber)]"
    : snapshot.peers.length > 0
    ? "bg-[var(--green)]"
    : "bg-[var(--text-tertiary)]";

  const statusLabel = !inTauri
    ? t.status.preview
    : daemonOffline
    ? t.status.offline
    : daemonLink === "unknown"
    ? t.status.waiting
    : snapshot.paused
    ? locale === "zh"
      ? "已暂停"
      : "Paused"
    : snapshot.peers.length > 0
    ? t.status.connectedCount(snapshot.peers.length)
    : t.status.waiting;

  const isMacOverlayTitlebar = inTauri && snapshot.os === "MacOS";

  return (
    <div className="h-screen w-screen flex overflow-hidden bg-[var(--bg-window)] text-[var(--text-primary)]">
      {/* Minimalist Native Sidebar */}
      <aside className="w-[224px] shrink-0 bg-[var(--bg-sidebar)] border-r border-[var(--border-hairline)] flex flex-col justify-between p-3 select-none">
        <div className="space-y-3.5">
          {isMacOverlayTitlebar && (
            <div data-tauri-drag-region className="h-6 -mt-1 -mx-1" />
          )}
          {/* Monochrome Brand Identity */}
          <div data-tauri-drag-region className="flex items-center justify-between gap-2 px-1.5 pt-1">
            <div className="flex items-center gap-2.5 min-w-0">
              <div className="w-8 h-8 rounded-[9px] bg-gradient-to-br from-[#3889fc] to-[#1c59d1] shadow-xs flex items-center justify-center text-white shrink-0">
                <BrandMark className="w-4.5 h-4.5" />
              </div>
              <div className="min-w-0">
                <div className="text-[14px] font-semibold tracking-tight leading-tight">
                  Rimless
                </div>
                <div className="flex items-center gap-1.5 mt-0.5 text-[11px] text-[var(--text-secondary)] truncate">
                  <span className={`w-1.5 h-1.5 rounded-full shrink-0 ${statusDotClass}`} />
                  <span className="truncate">{statusLabel}</span>
                </div>
              </div>
            </div>

            <button
              type="button"
              disabled={inTauri && !daemonOnline}
              onClick={handlePause}
              title={
                snapshot.paused
                  ? locale === "zh"
                    ? "恢复共享"
                    : "Resume sharing"
                  : locale === "zh"
                  ? "暂停共享"
                  : "Pause sharing"
              }
              className={`p-1.5 rounded-lg border transition cursor-pointer disabled:opacity-40 ${
                snapshot.paused
                  ? "border-[var(--amber)]/40 bg-[var(--amber-soft)] text-[var(--amber)]"
                  : "border-[var(--border-hairline)] bg-[var(--bg-card)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
              }`}
            >
              {snapshot.paused ? <Play className="w-3.5 h-3.5" /> : <Pause className="w-3.5 h-3.5" />}
            </button>
          </div>

          {/* Compact Search */}
          <div className="relative">
            <Search className="w-3.5 h-3.5 text-[var(--text-tertiary)] absolute left-2.5 top-1/2 -translate-y-1/2 pointer-events-none" />
            <input
              type="text"
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder={t.nav.searchPlaceholder}
              className="w-full rounded-lg bg-[var(--bg-card)] border border-[var(--border-hairline)] focus:border-[var(--accent)] pl-8 pr-6 py-1.5 text-[12px] text-[var(--text-primary)] placeholder:text-[var(--text-tertiary)] focus:outline-none"
            />
            {searchQuery && (
              <button
                type="button"
                onClick={() => setSearchQuery("")}
                className="absolute right-2 top-1/2 -translate-y-1/2 text-[var(--text-tertiary)] hover:text-[var(--text-primary)] cursor-pointer"
              >
                <X className="w-3.5 h-3.5" />
              </button>
            )}

            {searchQuery.trim() && (
              <div
                className="absolute left-0 right-0 top-full mt-1 z-30 rounded-xl border border-[var(--border-strong)] bg-[var(--bg-card)] overflow-hidden py-1"
                style={{ boxShadow: "0 10px 28px rgba(0,0,0,0.16)" }}
              >
                {searchResults.length === 0 ? (
                  <div className="px-3 py-2 text-[11.5px] text-[var(--text-tertiary)] text-center">
                    {t.nav.searchEmpty}
                  </div>
                ) : (
                  searchResults.map((item) => (
                    <button
                      key={item.id}
                      type="button"
                      onClick={() => jumpToSetting(item.section, item.id)}
                      className="w-full text-left px-3 py-1.5 hover:bg-[var(--bg-input)] transition cursor-pointer flex flex-col"
                    >
                      <span className="text-[12px] font-medium text-[var(--text-primary)] leading-snug">
                        {locale === "zh" ? item.zhLabel : item.enLabel}
                      </span>
                      <span className="text-[10.5px] text-[var(--text-tertiary)]">
                        {sectionLabel(item.section)}
                      </span>
                    </button>
                  ))
                )}
              </div>
            )}
          </div>

          {/* 3-Group Navigation */}
          <nav className="space-y-3">
            {navGroups.map((group) => (
              <div key={group.label} className="space-y-0.5">
                <div className="px-2.5 pb-0.5 text-[10.5px] font-semibold tracking-wide text-[var(--text-tertiary)]">
                  {group.label}
                </div>
                {group.items.map((item) => {
                  const active = section === item.id;
                  return (
                    <button
                      key={item.id}
                      type="button"
                      onClick={() => setSection(item.id)}
                      className={`w-full flex items-center justify-between px-2.5 py-1.5 rounded-lg text-[12.5px] font-medium transition cursor-pointer ${
                        active
                          ? "bg-[var(--bg-card)] text-[var(--text-primary)] shadow-xs border border-[var(--border-hairline)]"
                          : "text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-black/4 dark:hover:bg-white/4 border border-transparent"
                      }`}
                    >
                      <span className="flex items-center gap-2.5">
                        <span
                          className={
                            active ? "text-[var(--accent)]" : "text-[var(--text-tertiary)]"
                          }
                        >
                          {item.icon}
                        </span>
                        {item.label}
                      </span>
                      {item.badge && (
                        <span
                          className={`text-[10.5px] font-semibold px-1.5 py-0.2 rounded-full ${
                            item.badgeTone === "amber"
                              ? "bg-[var(--amber-soft)] text-[var(--amber)]"
                              : "bg-[var(--bg-input)] text-[var(--text-secondary)]"
                          }`}
                        >
                          {item.badge}
                        </span>
                      )}
                    </button>
                  );
                })}
              </div>
            ))}
          </nav>
        </div>

        {/* Footer */}
        <div className="space-y-2 pt-2.5 border-t border-[var(--border-hairline)]">
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={cycleTheme}
              className="flex-1 inline-flex items-center justify-center gap-1.5 rounded-md bg-[var(--bg-card)] border border-[var(--border-hairline)] py-1 text-[11px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] transition cursor-pointer"
            >
              {theme === "light" ? (
                <Sun className="w-3 h-3" />
              ) : theme === "dark" ? (
                <Moon className="w-3 h-3" />
              ) : (
                <SunMoon className="w-3 h-3" />
              )}
              {t.theme[theme]}
            </button>
            <button
              type="button"
              onClick={toggleLocale}
              title={locale === "zh" ? "切换为 English" : "Switch to 中文"}
              className="flex-1 inline-flex items-center justify-center rounded-md bg-[var(--bg-card)] border border-[var(--border-hairline)] py-1 text-[11px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] transition cursor-pointer"
            >
              {locale === "zh" ? "中文" : "English"}
            </button>
          </div>
          <div className="px-1 flex items-center justify-between text-[10.5px] text-[var(--text-tertiary)]">
            <span className="truncate">{snapshot.host_name || "Rimless"}</span>
            <span className="font-mono">v{appVersion}</span>
          </div>
        </div>
      </aside>

      {/* Main Content */}
      <div className="flex-1 flex flex-col min-w-0 overflow-hidden">
        {isMacOverlayTitlebar && (
          <div
            data-tauri-drag-region
            className="h-7 shrink-0 w-full select-none"
          />
        )}
        <main
          ref={mainScrollRef}
          className={`flex-1 flex flex-col min-w-0 overflow-y-auto px-6 ${
            isMacOverlayTitlebar ? "pt-1 pb-5" : "py-5"
          }`}
        >
        {autoCheck && newRelease && (
          <button
            className="mb-4 rounded-xl bg-[var(--accent-soft)] px-4 py-2 text-sm text-[var(--accent)] cursor-pointer"
            onClick={() => void openReleases().catch(() => showToast("https://github.com/kasaahx/rimless/releases"))}
          >
            {locale === "zh" ? `发现新版 ${newRelease}，查看发布页` : `${newRelease} available · View releases`}
          </button>
        )}
        {inTauri && daemonOffline && (
          <div className="mb-4 rounded-xl border border-[var(--amber)]/35 bg-[var(--amber-soft)] px-4 py-2.5 flex flex-wrap items-center justify-between gap-3">
            <div className="flex items-center gap-2.5">
              <AlertTriangle className="w-4 h-4 text-[var(--amber)] shrink-0" />
              <div>
                <div className="text-[12.5px] font-semibold text-[var(--text-primary)]">
                  {t.permissionBanner.daemonStoppedTitle}
                </div>
                <div className="text-[11.5px] text-[var(--text-secondary)]">
                  {t.permissionBanner.daemonStoppedDesc}
                </div>
              </div>
            </div>
            <button
              type="button"
              onClick={handleStartDaemon}
              className="rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[12px] font-medium px-3 py-1 transition cursor-pointer"
            >
              {t.permissionBanner.startNow}
            </button>
          </div>
        )}

        {inTauri && daemonOnline && !permissionsOk && (
          <div className="mb-4 rounded-xl border border-[var(--amber)]/35 bg-[var(--amber-soft)] px-4 py-2.5 flex flex-wrap items-center justify-between gap-3">
            <div className="flex items-center gap-2.5">
              <AlertTriangle className="w-4 h-4 text-[var(--amber)] shrink-0" />
              <div>
                <div className="text-[12.5px] font-semibold text-[var(--text-primary)]">
                  {snapshot.os === "MacOS"
                    ? t.permissionBanner.title
                    : locale === "zh"
                    ? "输入捕获未激活"
                    : "Input capture is not active"}
                </div>
                <div className="text-[11.5px] text-[var(--text-secondary)]">
                  {snapshot.os === "MacOS"
                    ? t.permissionBanner.desc
                    : locale === "zh"
                    ? "Windows 输入钩子未启动，请在「通用设置」页重启后台服务或以管理员权限运行。"
                    : "Windows input hooks are inactive. Restart the service or run Rimless as Administrator in General."}
                </div>
              </div>
            </div>
            <div className="flex items-center gap-2">
              {snapshot.os === "MacOS" && !snapshot.accessibility_trusted && (
                <button
                  type="button"
                  onClick={handleRequestAccessibility}
                  className="rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[11.5px] font-medium px-2.5 py-1 transition cursor-pointer"
                >
                  {t.permissionBanner.openAx}
                </button>
              )}
              {snapshot.os === "MacOS" && !(snapshot.input_monitoring_trusted ?? true) && (
                <button
                  type="button"
                  onClick={handleOpenInputMonitoring}
                  className="rounded-md bg-[var(--bg-card)] border border-[var(--border-hairline)] text-[var(--text-primary)] text-[11.5px] font-medium px-2.5 py-1 transition cursor-pointer"
                >
                  {t.permissionBanner.openInput}
                </button>
              )}
              {snapshot.os !== "MacOS" && (
                <button
                  type="button"
                  onClick={() => setSection("general")}
                  className="rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[11.5px] font-medium px-2.5 py-1 transition cursor-pointer"
                >
                  {locale === "zh" ? "前往通用设置" : "Open General"}
                </button>
              )}
            </div>
          </div>
        )}

        {inTauri && daemonOnline && permissionsOk && snapshot.secure_input_active && (
          <div className="mb-4 rounded-xl border border-[var(--amber)]/35 bg-[var(--amber-soft)] px-4 py-2.5 flex items-center gap-2.5">
            <AlertTriangle className="w-4 h-4 text-[var(--amber)] shrink-0" />
            <div className="text-[12px] text-[var(--text-primary)]">
              <span className="font-semibold mr-2">{t.permissionBanner.secureInputTitle}</span>
              <span className="text-[var(--text-secondary)]">
                {t.permissionBanner.secureInputDesc}
              </span>
            </div>
          </div>
        )}

        {pendingPeers.length > 0 && section !== "devices" && (
          <div className="mb-4 space-y-2">
            {pendingPeers.map((p) => (
              <div
                key={p.host_id}
                className={`rounded-xl border px-4 py-2.5 flex flex-wrap items-center justify-between gap-3 ${
                  p.key_changed
                    ? "border-[var(--red)]/40 bg-[var(--red-soft)]"
                    : "border-[var(--accent)]/35 bg-[var(--accent-soft)]"
                }`}
              >
                <div className="flex items-center gap-2.5 min-w-0">
                  <ShieldAlert
                    className={`w-4 h-4 shrink-0 ${
                      p.key_changed ? "text-[var(--red)]" : "text-[var(--accent)]"
                    }`}
                  />
                  <div className="flex flex-wrap items-center gap-2 text-[12.5px]">
                    <span className="font-semibold text-[var(--text-primary)]">
                      {t.devices.pendingBannerTitle}: {p.host_name}
                    </span>
                    <span className="font-mono text-[11px] px-1.5 py-0.5 rounded bg-[var(--bg-card)] border border-[var(--border-hairline)]">
                      {t.devices.securityCodeLabel} {formatPairCode(p.sas_code)}
                    </span>
                  </div>
                </div>
                <div className="flex items-center gap-1.5 shrink-0">
                  <button
                    type="button"
                    onClick={() => handleRejectPeer(p.host_id)}
                    className="inline-flex items-center gap-1 rounded-md bg-[var(--bg-card)] border border-[var(--border-strong)] text-[var(--text-primary)] text-[11.5px] font-medium px-2.5 py-1 cursor-pointer"
                  >
                    <X className="w-3 h-3" />
                    {t.devices.rejectBtn}
                  </button>
                  <button
                    type="button"
                    onClick={() => handleApprovePeer(p.host_id)}
                    className="inline-flex items-center gap-1 rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[11.5px] font-medium px-3 py-1 cursor-pointer"
                  >
                    <Check className="w-3 h-3" />
                    {t.devices.approveBtn}
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}

        {pendingIncomingFiles.length > 0 && section !== "devices" && (
          <div className="mb-4 space-y-2">
            {pendingIncomingFiles.map((xf) => (
              <div
                key={`banner-file-${xf.peer_host_id}-${xf.transfer_id}`}
                className="rounded-xl border border-[var(--accent)]/35 bg-[var(--accent-soft)] px-4 py-2.5 flex flex-wrap items-center justify-between gap-3"
              >
                <div className="flex items-center gap-2.5 min-w-0 text-[12.5px]">
                  <FileDown className="w-4 h-4 text-[var(--accent)] shrink-0" />
                  <span className="font-semibold text-[var(--text-primary)] truncate">
                    {hostMeta[xf.peer_host_id]?.name ?? xf.peer_host_id}
                  </span>
                  <span className="text-[var(--text-secondary)] truncate">
                    {locale === "zh" ? "发来文件" : "sent"} “{xf.file_name}” ({formatBytes(xf.total_bytes)})
                  </span>
                </div>
                <div className="flex items-center gap-1.5 shrink-0">
                  <button
                    type="button"
                    onClick={() => handleRejectIncomingFile(xf.peer_host_id, xf.transfer_id)}
                    className="inline-flex items-center gap-1 rounded-md bg-[var(--bg-card)] border border-[var(--border-strong)] text-[var(--text-primary)] text-[11.5px] font-medium px-2.5 py-1 cursor-pointer"
                  >
                    {t.devices.rejectFileBtn}
                  </button>
                  <button
                    type="button"
                    onClick={() => handleAcceptIncomingFile(xf.peer_host_id, xf.transfer_id)}
                    className="inline-flex items-center gap-1 rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[11.5px] font-medium px-3 py-1 cursor-pointer"
                  >
                    {t.devices.acceptFileBtn}
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}

        <div className="flex-1 min-h-0">
          {section === "displays" && (
            <DisplayCanvas
              locale={locale}
              isDark={isDark}
              localHostId={snapshot.host_id}
              localHostName={snapshot.host_name}
              localOs={snapshot.os}
              pairCode={daemonOnline ? snapshot.pair_code ?? "" : ""}
              activeHostId={activeHostId}
              cursorLocked={snapshot.cursor_locked}
              peers={snapshot.peers}
              pausedHostIds={[
                ...(snapshot.known_peers ?? [])
                  .filter(
                    (p) =>
                      p.disabled ||
                      p.presence === "paused" ||
                      p.remote_paused ||
                      p.presence === "remote_paused"
                  )
                  .map((p) => p.host_id),
                ...(snapshot.peers ?? [])
                  .filter((p) => p.remote_paused)
                  .map((p) => p.host_id),
              ]}
              displays={[...snapshot.displays, ...(snapshot.offline_displays ?? [])]}
              hostMeta={hostMeta}
              onCommitBatchOrigins={handleCommitBatchOrigins}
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
              highlightId={highlightId}
              onSwitchHost={handleSwitchHost}
              onSavePairCode={handleSavePairCode}
              onToggleAwdl={handleToggleAwdl}
              onRefreshDiscovery={handleRefreshDiscovery}
              onConnectPeer={handleConnectPeer}
              onRemoveDirectAddr={handleRemoveDirectAddr}
              onApprovePeer={handleApprovePeer}
              onRejectPeer={handleRejectPeer}
              onRevokePeer={handleRevokePeer}
              onPickAndSendFile={handlePickAndSendFile}
              onPullRemoteContext={handlePullRemoteContext}
              onAcceptIncomingFile={handleAcceptIncomingFile}
              onRejectIncomingFile={handleRejectIncomingFile}
              onSetFileSharing={handleFileSharing}
              onSetIncomingFileSharing={handleIncomingFileSharing}
              onSetContextPullPermission={handleSetContextPullPermission}
              onOpenScreenCapture={handleOpenScreenCapture}
              onSetPeerDirection={handleSetPeerDirection}
              onSetPeerDisabled={handleSetPeerDisabled}
              onSetDeviceName={handleSetDeviceName}
              onOpenScopedInput={(targetSection, hostId) => {
                setInputScope(hostId);
                setSection(targetSection);
              }}
              onGoToDisplays={() => setSection("displays")}
            />
          )}

          {section === "crossing" && (
            <CrossingSyncView
              locale={locale}
              snapshot={snapshot}
              highlightId={highlightId}
              onUpdateSafety={handleUpdateSafety}
              onPickFileSaveDir={handlePickFileSaveDir}
              onResetFileSaveDir={handleResetFileSaveDir}
              onGoToDevices={() => setSection("devices")}
            />
          )}

          {section === "clipboard" && (
            <ClipboardView
              locale={locale}
              snapshot={snapshot}
              hotkeys={snapshot.hotkeys ?? DEFAULT_HOTKEYS}
              highlightId={highlightId}
              onUpdateSafety={handleUpdateSafety}
              onUpdateHistoryConfig={handleUpdateClipboardHistoryConfig}
              onUpdateHotkeys={handleUpdateHotkeys}
              onClearHistory={handleClearClipboardHistory}
            />
          )}

          {section === "keyboard" && (
            <KeyboardScrollView
              locale={locale}
              snapshot={snapshot}
              scope={inputScope}
              onScopeChange={setInputScope}
              hotkeys={snapshot.hotkeys ?? DEFAULT_HOTKEYS}
              highlightId={highlightId}
              onUpdateKeyRules={handleKeyRulesUpdate}
              onUpdateHotkeys={handleUpdateHotkeys}
              onSetPeerInputOverride={handleSetPeerInputOverride}
              onGoToClipboard={() => jumpToSetting("clipboard", "setting-clipboard-hotkey")}
            />
          )}

          {section === "pointer" && (
            <PointerTrackpadView
              locale={locale}
              snapshot={snapshot}
              scope={inputScope}
              onScopeChange={setInputScope}
              highlightId={highlightId}
              onUpdateScroll={handleUpdateScroll}
              onGestureModeChange={handleGestureModeChange}
              onUpdateGestureRules={handleUpdateGestureRules}
              onUpdateSafety={handleUpdateSafety}
              onSetPeerInputOverride={handleSetPeerInputOverride}
            />
          )}

          {section === "logs" && (
            <div id="setting-activity" className="max-w-[920px] mx-auto space-y-4 pb-8">
              <PageHeader
                title={t.nav.logs}
                subtitle={
                  locale === "zh"
                    ? "查看连接、跨屏日志与实时键鼠事件映射。"
                    : "Inspect daemon logs and live pointer/keyboard translation."
                }
              />
              <ActivityLogsView
                locale={locale}
                snapshot={snapshot}
                inTauri={inTauri}
                onFetchLogs={handleFetchLogs}
                onClearLogs={handleClearLogs}
                onFetchInputActivity={handleFetchInputActivity}
              />
            </div>
          )}

          {section === "general" && (
            <GeneralSafetyView
              autoCheck={autoCheck}
              onAutoCheck={(enabled) => {
                localStorage.setItem("rimless-auto-check", enabled ? "1" : "0");
                setAutoCheck(enabled);
                if (inTauri && daemonOnline) {
                  void setUiPrefs({ checkUpdates: enabled }).catch(console.error);
                }
              }}
              locale={locale}
              snapshot={snapshot}
              daemonOnline={daemonOnline}
              autostartEnabled={autostartEnabled}
              autostartBusy={autostartBusy}
              highlightId={highlightId}
              onUpdateSafety={handleUpdateSafety}
              onRequestAccessibility={handleRequestAccessibility}
              onOpenInputMonitoring={handleOpenInputMonitoring}
              onOpenScreenCapture={handleOpenScreenCapture}
              onStartDaemon={handleStartDaemon}
              onStopDaemon={handleStopDaemon}
              onRestartElevated={handleRestartElevated}
              onToggleAutostart={handleToggleAutostart}
              onInstallAutostart={handleInstallAutostart}
              onExportDiagnostics={handleExportDiagnostics}
              onOpenConfigDir={handleOpenConfigDir}
              onResetSettings={handleResetSettings}
              onResetLocalData={handleResetLocalData}
              onClearDataAndUninstall={handleClearDataAndUninstall}
            />
          )}
        </div>
      </main>
      </div>

      {toast && (
        <div
          className="fixed bottom-4 right-5 z-50 flex items-center gap-2.5 rounded-full border border-[var(--border-strong)] bg-[var(--bg-card)]/95 px-3.5 py-1.5 text-[12px] font-medium text-[var(--text-primary)] backdrop-blur-md"
          style={{ boxShadow: "0 6px 20px rgba(0,0,0,0.14)" }}
        >
          <span>{toast.message}</span>
          {toast.action && (
            <button
              type="button"
              onClick={toast.action.onClick}
              className="rounded-full bg-[var(--accent)] px-2.5 py-0.5 text-[11px] font-semibold text-white hover:bg-[var(--accent-hover)] transition cursor-pointer"
            >
              {toast.action.label}
            </button>
          )}
        </div>
      )}
    </div>
  );
};

export default App;
