import { version } from "../package.json";
import { invoke } from "@tauri-apps/api/core";
import type {
  ClipboardMode,
  CommandReply,
  DaemonStatusSnapshot,
  GestureMode,
  HotkeysConfig,
  KeyRuleConfig,
  ScrollProfile,
} from "./types";

export const DEFAULT_HOTKEYS: HotkeysConfig = {
  pause: { ctrl: true, alt: true, shift: false, super_key: false, key: "KeyP" },
  switch_host: { ctrl: true, alt: true, shift: false, super_key: false, key: "Tab" },
  cursor_lock: { ctrl: true, alt: true, shift: false, super_key: false, key: "KeyL" },
};

export const DEFAULT_KEY_RULES: KeyRuleConfig = {
  physical_remaps: {},
  mac_to_windows_remaps: {},
  windows_to_mac_remaps: {},
  swap_super_control_cross_os: false,
  preserve_native_ctrl_apps: [
    "windowsterminal",
    "wt.exe",
    "wezterm",
    "alacritty",
    "ghostty",
    "iterm",
    "terminal",
    "code",
    "cursor",
  ],
  chord_rules: [],
};

export const DEFAULT_SCROLL_PROFILE: ScrollProfile = {
  invert_vertical: false,
  invert_horizontal: false,
  multiplier: 1.0,
  pixels_per_line: 36.0,
};

export function setTrayLocale(locale: "zh" | "en"): Promise<void> {
  return invoke("set_tray_locale", { locale });
}

export async function openReleases(): Promise<void> {
  if (isTauriRuntime()) return invoke("open_releases");
  window.open("https://github.com/kasaahx/rimless/releases", "_blank", "noopener,noreferrer");
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

/** Realistic Mac + Windows desk preview used only when viewing the UI outside Tauri (`pnpm dev`). */
export const DEMO_SNAPSHOT: DaemonStatusSnapshot = {
  version,
  protocol_version: 3,
  host_id: "laptop-00000001",
  host_name: "MacBook Pro",
  os: "MacOS",
  fingerprint: "0123456789abcdef",
  accessibility_trusted: true,
  input_monitoring_trusted: true,
  capture_active: true,
  connected: true,
  active_target_host_id: null,
  transport: "ip",
  interface_name: "en0",
  control_state: "local",
  cursor_locked: false,
  gesture_mode: "multitouch",
  direction: "bidirectional",
  edge_push_px: 6,
  normalize_pointer_speed: true,
  last_heartbeat_rtt_us: 1420,
  udp_datagrams_sent: 18420,
  udp_datagrams_received: 9130,
  udp_replay_drops: 0,
  udp_auth_failures: 0,
  uptime_secs: 4215,
  key_rules: DEFAULT_KEY_RULES,
  hotkeys: DEFAULT_HOTKEYS,
  pair_code: "849201",
  shake_to_recall: true,
  prevent_fullscreen_crossing: false,
  fullscreen_active: false,
  mouse_wheel_scroll: { ...DEFAULT_SCROLL_PROFILE },
  trackpad_scroll: { ...DEFAULT_SCROLL_PROFILE },
  clipboard_enabled: true,
  clipboard_mode: "bidirectional",
  clipboard_max_mb: 16,
  awdl_enabled: false,
  manual_peers: [],
  peers: [
    {
      host_id: "desktop-00000002",
      host_name: "Windows PC",
      os: "Windows",
      sas_code: "739-204",
      transport: "ip",
      interface_name: "en0",
      direction: "bidirectional",
      last_heartbeat_rtt_us: 1420,
      udp_datagrams_sent: 12110,
      udp_datagrams_received: 6420,
      udp_replay_drops: 0,
      udp_auth_failures: 0,
    },
  ],
  displays: [
    {
      host_id: "laptop-00000001",
      display_id: "cg-1",
      name: "内置视网膜显示器",
      primary: true,
      logical_rect: { x: 0, y: 0, width: 1728, height: 1117 },
      dpi_scale: 2.0,
      physical_mm: { width_mm: 344, height_mm: 222 },
      canvas_origin_mm: { x: 0, y: 0 },
    },
    {
      host_id: "desktop-00000002",
      display_id: "win-0",
      name: "4K 主显示器",
      primary: true,
      logical_rect: { x: 0, y: 0, width: 3840, height: 2160 },
      dpi_scale: 3.0,
      physical_mm: { width_mm: 597, height_mm: 336 },
      canvas_origin_mm: { x: -126.5, y: -336 },
    },
  ],
  known_peers: [
    {
      host_id: "desktop-00000002",
      host_name: "Windows PC",
      os: "Windows",
      presence: "connected",
      trusted: true,
      last_addr: "192.0.2.29:24820",
    },
  ],
};

export async function fetchStatus(): Promise<CommandReply> {
  return invoke<CommandReply>("get_status");
}

export async function switchHost(targetHostId?: string | null): Promise<CommandReply> {
  return invoke<CommandReply>("switch_host", { targetHostId: targetHostId ?? null });
}

export async function setCursorLock(locked?: boolean | null): Promise<CommandReply> {
  return invoke<CommandReply>("set_cursor_lock", { locked: locked ?? null });
}

export async function setDisplayOrigin(
  hostId: string,
  displayId: string,
  x: number,
  y: number
): Promise<CommandReply> {
  return invoke<CommandReply>("set_display_origin", {
    hostId,
    displayId,
    x,
    y,
  });
}

export async function resetLayout(): Promise<CommandReply> {
  return invoke<CommandReply>("reset_layout");
}

export async function setEdgePushPx(px: number): Promise<CommandReply> {
  return invoke<CommandReply>("set_edge_push_px", { px });
}

export interface SafetyPatch {
  edgePushPx?: number | null;
  deadCornerMm?: number | null;
  switchDelayMs?: number | null;
  doubleTapToSwitch?: boolean | null;
  shakeToRecall?: boolean | null;
  preventFullscreenCrossing?: boolean | null;
  normalizePointerSpeed?: boolean | null;
  clipboardEnabled?: boolean | null;
  clipboardMode?: ClipboardMode | null;
  clipboardMaxMb?: number | null;
  syncLockKeys?: boolean | null;
  syncScreenLock?: boolean | null;
  startMinimized?: boolean | null;
}

export async function setSafety(opts: SafetyPatch): Promise<CommandReply> {
  return invoke<CommandReply>("set_safety", {
    edgePushPx: opts.edgePushPx ?? null,
    deadCornerMm: opts.deadCornerMm ?? null,
    switchDelayMs: opts.switchDelayMs ?? null,
    doubleTapToSwitch: opts.doubleTapToSwitch ?? null,
    shakeToRecall: opts.shakeToRecall ?? null,
    preventFullscreenCrossing: opts.preventFullscreenCrossing ?? null,
    normalizePointerSpeed: opts.normalizePointerSpeed ?? null,
    clipboardEnabled: opts.clipboardEnabled ?? null,
    clipboardMode: opts.clipboardMode ?? null,
    clipboardMaxMb: opts.clipboardMaxMb ?? null,
    syncLockKeys: opts.syncLockKeys ?? null,
    syncScreenLock: opts.syncScreenLock ?? null,
    startMinimized: opts.startMinimized ?? null,
  });
}

export async function setScrollProfiles(
  mouseWheel: ScrollProfile,
  trackpad: ScrollProfile
): Promise<CommandReply> {
  return invoke<CommandReply>("set_scroll_profiles", {
    mouseWheel,
    trackpad,
  });
}

export async function setGestureMode(mode: GestureMode): Promise<CommandReply> {
  return invoke<CommandReply>("set_gesture_mode", { mode });
}

export async function setKeyRules(keyRules: KeyRuleConfig): Promise<CommandReply> {
  return invoke<CommandReply>("set_key_rules", { keyRules });
}

export async function setHotkeys(hotkeys: HotkeysConfig): Promise<CommandReply> {
  return invoke<CommandReply>("set_hotkeys", { hotkeys });
}

export async function setPairCode(pairCode: string): Promise<CommandReply> {
  return invoke<CommandReply>("set_pair_code", { pairCode });
}

export async function setAwdl(enabled: boolean): Promise<CommandReply> {
  return invoke<CommandReply>("set_awdl", { enabled });
}

export async function connectPeer(addr: string): Promise<CommandReply> {
  return invoke<CommandReply>("connect_peer", { addr });
}

export async function approvePeer(hostId?: string | null): Promise<CommandReply> {
  return invoke<CommandReply>("approve_peer", { hostId: hostId ?? null });
}

export async function rejectPeer(hostId: string): Promise<CommandReply> {
  return invoke<CommandReply>("reject_peer", { hostId });
}

export async function revokePeer(hostId: string): Promise<CommandReply> {
  return invoke<CommandReply>("revoke_peer", { hostId });
}

export async function setIncomingFileSharing(hostId: string, enabled: boolean): Promise<CommandReply> {
  return invoke<CommandReply>("set_incoming_file_sharing", { hostId, enabled });
}

export async function acceptIncomingFile(peerHostId: string, transferId: number): Promise<CommandReply> {
  return invoke<CommandReply>("accept_incoming_file", { peerHostId, transferId });
}

export async function rejectIncomingFile(peerHostId: string, transferId: number): Promise<CommandReply> {
  return invoke<CommandReply>("reject_incoming_file", { peerHostId, transferId });
}

export async function sendFile(path: string, targetHostId?: string | null): Promise<CommandReply> {
  return invoke<CommandReply>("send_file", {
    targetHostId: targetHostId ?? null,
    path,
  });
}

export async function pickAndSendFile(targetHostId?: string | null): Promise<CommandReply> {
  return invoke<CommandReply>("pick_and_send_file", {
    targetHostId: targetHostId ?? null,
  });
}

export async function fetchLogs(sinceSeq = 0, limit = 200): Promise<CommandReply> {
  return invoke<CommandReply>("get_logs", { sinceSeq, limit });
}

export async function exportDiagnostics(): Promise<CommandReply> {
  return invoke<CommandReply>("export_diagnostics");
}

export async function startMeshDaemon(): Promise<string> {
  return invoke<string>("start_daemon");
}

export async function stopMeshDaemon(): Promise<CommandReply> {
  return invoke<CommandReply>("stop_daemon");
}

export async function requestAccessibility(): Promise<string> {
  return invoke<string>("request_accessibility");
}

export async function openInputMonitoringSettings(): Promise<string> {
  return invoke<string>("open_input_monitoring_settings");
}

export async function setPaused(paused: boolean): Promise<CommandReply> {
  return invoke<CommandReply>("set_paused", { paused });
}

export async function setFileSharing(hostId: string | null, enabled: boolean): Promise<CommandReply> {
  return invoke<CommandReply>("set_file_sharing", { hostId, enabled });
}

export async function installAutostart(): Promise<string> {
  return invoke<string>("install_autostart");
}

export async function uninstallAutostart(): Promise<string> {
  return invoke<string>("uninstall_autostart");
}
