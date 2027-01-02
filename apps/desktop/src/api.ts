import { version } from "../package.json";
import { orderedWrites } from "./daemonLink";
import { invoke } from "@tauri-apps/api/core";
import type {
  ClipboardHistoryConfig,
  ClipboardMode,
  CommandReply,
  CrossingModifier,
  DaemonStatusSnapshot,
  GestureMode,
  GestureRuleConfig,
  HotkeyBinding,
  HotkeysConfig,
  KeyRuleConfig,
  OsKind,
  PeerDirection,
  PeerInputOverride,
  ScrollProfile,
} from "./types";

export const DEFAULT_IGNORED_CLIPBOARD_APPS: string[] = [
  "1password",
  "keepass",
  "bitwarden",
  "keychain",
  "enpass",
  "dashlane",
  "lastpass",
];

export const DEFAULT_CLIPBOARD_HISTORY: ClipboardHistoryConfig = {
  enabled: true,
  max_entries: 200,
  max_blob_mb: 200,
  persist: true,
  auto_paste: true,
  popup_position: "cursor",
  hover_preview: true,
  ignored_apps: [...DEFAULT_IGNORED_CLIPBOARD_APPS],
};

export function defaultClipboardHotkey(os: OsKind): HotkeyBinding {
  if (os === "MacOS") {
    return { ctrl: false, alt: false, shift: true, super_key: true, key: "KeyV" };
  }
  return { ctrl: true, alt: false, shift: true, super_key: false, key: "KeyV" };
}

export const DEFAULT_HOTKEYS: HotkeysConfig = {
  pause: { ctrl: true, alt: true, shift: false, super_key: false, key: "KeyP" },
  switch_host: { ctrl: true, alt: true, shift: false, super_key: false, key: "Tab" },
  cursor_lock: { ctrl: true, alt: true, shift: false, super_key: false, key: "KeyL" },
  grab_context: { ctrl: true, alt: true, shift: false, super_key: false, key: "KeyG" },
  clipboard_history: { ctrl: false, alt: false, shift: true, super_key: true, key: "KeyV" },
};

export const DEFAULT_KEY_RULES: KeyRuleConfig = {
  preset_mode: "by-name",
  mac_to_windows_remaps: {},
  windows_to_mac_remaps: {},
  chord_rules: [],
};

export const DEFAULT_GESTURE_RULES: GestureRuleConfig = {
  mappings: {},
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

export function releasePlatform(): Promise<string | null> {
  return invoke("release_platform");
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
  protocol_version: 6,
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
  gesture_mode: "shortcut",
  gesture_rules: DEFAULT_GESTURE_RULES,
  edge_push_px: 120,
  normalize_pointer_speed: true,
  pointer_speed: 1.0,
  last_heartbeat_rtt_us: 1420,
  udp_datagrams_sent: 18420,
  udp_datagrams_received: 9130,
  udp_replay_drops: 0,
  udp_auth_failures: 0,
  uptime_secs: 4215,
  key_rules: DEFAULT_KEY_RULES,
  peer_overrides: {},
  peer_directions: {
    "desktop-00000002": "bidirectional",
    "studio-00000003": "outgoing-only",
  },
  hotkeys: DEFAULT_HOTKEYS,
  pair_code: "849201",
  shake_to_recall: true,
  prevent_fullscreen_crossing: false,
  fullscreen_active: false,
  mouse_wheel_scroll: { ...DEFAULT_SCROLL_PROFILE },
  trackpad_scroll: { ...DEFAULT_SCROLL_PROFILE },
  clipboard_mode: "bidirectional",
  clipboard_max_mb: 16,
  clipboard_history: DEFAULT_CLIPBOARD_HISTORY,
  ui: { locale: null, theme: "auto", check_updates: false },
  awdl_enabled: false,
  manual_peers: [],
  peers: [
    {
      host_id: "desktop-00000002",
      host_name: "Windows Workstation",
      os: "Windows",
      sas_code: "739204",
      transport: "ip",
      interface_name: "en0",
      remote_addr: "192.168.1.42:24820",
      direction: "bidirectional",
      has_input_override: false,
      last_heartbeat_rtt_us: 1420,
      udp_datagrams_sent: 12110,
      udp_datagrams_received: 6420,
      udp_replay_drops: 0,
      udp_auth_failures: 0,
    },
    {
      host_id: "studio-00000003",
      host_name: "Mac Studio",
      os: "MacOS",
      sas_code: "518902",
      transport: "awdl",
      interface_name: "awdl0",
      remote_addr: null,
      direction: "outgoing-only",
      has_input_override: false,
      last_heartbeat_rtt_us: 3200,
      udp_datagrams_sent: 6310,
      udp_datagrams_received: 2710,
      udp_replay_drops: 0,
      udp_auth_failures: 0,
    },
  ],
  displays: [
    {
      host_id: "laptop-00000001",
      display_id: "cg-1",
      name: "Built-in Retina",
      primary: true,
      logical_rect: { x: 0, y: 0, width: 1728, height: 1117 },
      dpi_scale: 2.0,
      physical_mm: { width_mm: 344, height_mm: 222 },
      canvas_origin_mm: { x: 0, y: 0 },
    },
    {
      host_id: "desktop-00000002",
      display_id: "win-0",
      name: "4K Display",
      primary: true,
      logical_rect: { x: 0, y: 0, width: 3840, height: 2160 },
      dpi_scale: 2.0,
      physical_mm: { width_mm: 597, height_mm: 336 },
      canvas_origin_mm: { x: 0, y: -336 },
    },
    {
      host_id: "studio-00000003",
      display_id: "mac-2",
      name: "Vertical 27\"",
      primary: true,
      logical_rect: { x: 0, y: 0, width: 1440, height: 2560 },
      dpi_scale: 2.0,
      physical_mm: { width_mm: 336, height_mm: 597 },
      canvas_origin_mm: { x: -336, y: -336 },
    },
  ],
  known_peers: [
    {
      host_id: "desktop-00000002",
      host_name: "Windows Workstation",
      os: "Windows",
      presence: "connected",
      trusted: true,
      last_addr: "192.168.1.42:24820",
    },
    {
      host_id: "studio-00000003",
      host_name: "Mac Studio",
      os: "MacOS",
      presence: "connected",
      trusted: true,
      last_addr: null,
    },
  ],
};

const enqueueSetting = orderedWrites();

function daemonRpc(
  method: string,
  params: Record<string, unknown> = {}
): Promise<CommandReply> {
  const send = () => invoke<CommandReply>("daemon_rpc", { request: { method, ...params } });
  return method.startsWith("set_") || method === "reset_layout" ? enqueueSetting(send) : send();
}

export function fetchStatus(): Promise<CommandReply> {
  return daemonRpc("status");
}

export function switchHost(targetHostId?: string | null): Promise<CommandReply> {
  return daemonRpc("switch_host", { target_host_id: targetHostId ?? null });
}

export function setCursorLock(locked?: boolean | null): Promise<CommandReply> {
  return daemonRpc("set_cursor_lock", { locked: locked ?? null });
}

export function setDisplayOrigins(
  origins: Array<{ host_id: string; display_id: string; origin_mm: { x: number; y: number } }>
): Promise<CommandReply> {
  return daemonRpc("set_display_origins", { origins });
}

export function resetLayout(): Promise<CommandReply> {
  return daemonRpc("reset_layout");
}

export interface SafetyPatch {
  edgePushPx?: number | null;
  deadCornerMm?: number | null;
  crossingModifier?: CrossingModifier | null;
  shakeToRecall?: boolean | null;
  preventFullscreenCrossing?: boolean | null;
  normalizePointerSpeed?: boolean | null;
  pointerSpeed?: number | null;
  clipboardMode?: ClipboardMode | null;
  clipboardMaxMb?: number | null;
  syncLockKeys?: boolean | null;
  syncScreenLock?: boolean | null;
  startMinimized?: boolean | null;
  fileSaveDir?: string | null;
}

export function setSafety(opts: SafetyPatch): Promise<CommandReply> {
  return daemonRpc("set_safety", {
    edge_push_px: opts.edgePushPx ?? null,
    dead_corner_mm: opts.deadCornerMm ?? null,
    crossing_modifier: opts.crossingModifier ?? null,
    shake_to_recall: opts.shakeToRecall ?? null,
    prevent_fullscreen_crossing: opts.preventFullscreenCrossing ?? null,
    normalize_pointer_speed: opts.normalizePointerSpeed ?? null,
    pointer_speed: opts.pointerSpeed ?? null,
    clipboard_mode: opts.clipboardMode ?? null,
    clipboard_max_mb: opts.clipboardMaxMb ?? null,
    sync_lock_keys: opts.syncLockKeys ?? null,
    sync_screen_lock: opts.syncScreenLock ?? null,
    start_minimized: opts.startMinimized ?? null,
    file_save_dir: opts.fileSaveDir ?? null,
  });
}

export interface UiPrefsPatch {
  locale?: string | null;
  theme?: string | null;
  checkUpdates?: boolean | null;
}

export function setUiPrefs(opts: UiPrefsPatch): Promise<CommandReply> {
  return daemonRpc("set_ui_prefs", {
    locale: opts.locale ?? null,
    theme: opts.theme ?? null,
    check_updates: opts.checkUpdates ?? null,
  });
}

export function setScrollProfiles(
  mouseWheel: ScrollProfile,
  trackpad: ScrollProfile
): Promise<CommandReply> {
  return daemonRpc("set_scroll_profiles", { mouse_wheel: mouseWheel, trackpad });
}

export function setGestureMode(mode: GestureMode): Promise<CommandReply> {
  return daemonRpc("set_gesture_mode", { mode });
}

export function setGestureRules(gestureRules: GestureRuleConfig): Promise<CommandReply> {
  return daemonRpc("set_gesture_rules", { gesture_rules: gestureRules });
}

export function setKeyRules(keyRules: KeyRuleConfig): Promise<CommandReply> {
  return daemonRpc("set_key_rules", { key_rules: keyRules });
}

export function setPeerDirection(hostId: string, direction: PeerDirection): Promise<CommandReply> {
  return daemonRpc("set_peer_direction", { host_id: hostId, direction });
}

export function setPeerInputOverride(
  hostId: string,
  inputOverride: PeerInputOverride | null
): Promise<CommandReply> {
  return daemonRpc("set_peer_input_override", {
    host_id: hostId,
    input_override: inputOverride,
  });
}

export function setDeviceName(hostId: string | null, displayName: string): Promise<CommandReply> {
  return daemonRpc("set_device_name", { host_id: hostId, display_name: displayName });
}

export function setPeerDisabled(hostId: string, disabled: boolean): Promise<CommandReply> {
  return daemonRpc("set_peer_disabled", { host_id: hostId, disabled });
}

export function setHotkeys(hotkeys: HotkeysConfig): Promise<CommandReply> {
  return daemonRpc("set_hotkeys", { hotkeys });
}

export function setPairCode(pairCode: string): Promise<CommandReply> {
  return daemonRpc("set_pair_code", { pair_code: pairCode });
}

export function setAwdl(enabled: boolean): Promise<CommandReply> {
  return daemonRpc("set_awdl", { enabled });
}

export function refreshDiscovery(): Promise<CommandReply> {
  return daemonRpc("refresh_discovery");
}

export function connectPeer(
  addr: string,
  pairCode?: string | null,
  hostId?: string | null
): Promise<CommandReply> {
  return daemonRpc("connect_peer", {
    addr,
    host_id: hostId ?? null,
    pair_code: pairCode ?? null,
  });
}

export function removeDirectAddr(addr: string): Promise<CommandReply> {
  return daemonRpc("remove_direct_addr", { addr });
}

export function approvePeer(hostId?: string | null): Promise<CommandReply> {
  return daemonRpc("approve_peer", { host_id: hostId ?? null });
}

export function rejectPeer(hostId: string): Promise<CommandReply> {
  return daemonRpc("reject_peer", { host_id: hostId });
}

export function revokePeer(hostId: string): Promise<CommandReply> {
  return daemonRpc("revoke_peer", { host_id: hostId });
}

export function setIncomingFileSharing(hostId: string, enabled: boolean): Promise<CommandReply> {
  return daemonRpc("set_incoming_file_sharing", { host_id: hostId, enabled });
}

export function acceptIncomingFile(peerHostId: string, transferId: number): Promise<CommandReply> {
  return daemonRpc("accept_incoming_file", {
    peer_host_id: peerHostId,
    transfer_id: transferId,
  });
}

export function rejectIncomingFile(peerHostId: string, transferId: number): Promise<CommandReply> {
  return daemonRpc("reject_incoming_file", {
    peer_host_id: peerHostId,
    transfer_id: transferId,
  });
}

export function fetchLogs(sinceSeq = 0, limit = 500): Promise<CommandReply> {
  return daemonRpc("get_logs", { since_seq: sinceSeq, limit });
}

export function clearLogs(): Promise<CommandReply> {
  return daemonRpc("clear_logs");
}

export function fetchInputActivity(
  sinceSeq = 0,
  limit = 160,
  enableCapture = true
): Promise<CommandReply> {
  return daemonRpc("get_input_activity", {
    since_seq: sinceSeq,
    limit,
    enable_capture: enableCapture,
  });
}

export function exportDiagnostics(): Promise<CommandReply> {
  return daemonRpc("export_diagnostics");
}

export function setPaused(paused: boolean): Promise<CommandReply> {
  return daemonRpc("set_paused", { paused });
}

export function setFileSharing(hostId: string | null, enabled: boolean): Promise<CommandReply> {
  return daemonRpc("set_file_sharing", { host_id: hostId, enabled });
}

export function pickAndSendFile(targetHostId?: string | null): Promise<CommandReply> {
  return invoke<CommandReply>("pick_and_send_file", {
    targetHostId: targetHostId ?? null,
  });
}

export function getAutostartStatus(): Promise<boolean> {
  return invoke<boolean>("get_autostart_status");
}

export function pickFileSaveDir(): Promise<CommandReply> {
  return invoke<CommandReply>("pick_file_save_dir");
}

export function revealInFolder(path: string): Promise<void> {
  return invoke<void>("reveal_in_folder", { path });
}

export function startMeshDaemon(): Promise<string> {
  return invoke<string>("start_daemon");
}

export function stopMeshDaemon(): Promise<CommandReply | null> {
  return invoke<CommandReply | null>("stop_daemon");
}

export function restartDaemonElevated(): Promise<string> {
  return invoke<string>("restart_daemon_elevated");
}

export function requestAccessibility(): Promise<string> {
  return invoke<string>("request_accessibility");
}

export function openInputMonitoringSettings(): Promise<string> {
  return invoke<string>("open_input_monitoring_settings");
}

export function openScreenCaptureSettings(): Promise<string> {
  return invoke<string>("open_screen_capture_settings");
}

export function setContextPullPermission(
  hostId: string,
  enabled: boolean
): Promise<CommandReply> {
  return daemonRpc("set_context_pull_permission", { host_id: hostId, enabled });
}

export function pullRemoteContext(
  targetHostId?: string | null,
  opts?: {
    scope?: "active-window" | "metadata-only" | { display: { display_id: string | null } };
    maxWidth?: number | null;
    copyToClipboard?: boolean;
  }
): Promise<CommandReply> {
  return daemonRpc("pull_remote_context", {
    target_host_id: targetHostId ?? null,
    scope: opts?.scope ?? "active-window",
    max_width: opts?.maxWidth ?? null,
    copy_to_clipboard: opts?.copyToClipboard ?? true,
    save_path: null,
  });
}

export function installAutostart(): Promise<string> {
  return invoke<string>("install_autostart");
}

export function uninstallAutostart(): Promise<string> {
  return invoke<string>("uninstall_autostart");
}

export function openConfigDir(): Promise<void> {
  return invoke<void>("open_config_dir");
}

export function resetSettings(): Promise<string> {
  return invoke<string>("reset_settings");
}

export function resetLocalData(): Promise<string> {
  return invoke<string>("reset_local_data");
}

export function clearDataAndUninstall(): Promise<string> {
  return invoke<string>("clear_data_and_uninstall");
}

export function getClipboardHistory(params?: {
  query?: string | null;
  kind?: string | null;
  sourceHostId?: string | null;
  pinnedOnly?: boolean;
  limit?: number;
}): Promise<CommandReply> {
  return daemonRpc("get_clipboard_history", {
    query: params?.query ?? null,
    kind: params?.kind ?? null,
    source_host_id: params?.sourceHostId ?? null,
    pinned_only: params?.pinnedOnly ?? false,
    limit: params?.limit ?? 80,
  });
}

export function getClipboardEntry(id: number): Promise<CommandReply> {
  return daemonRpc("get_clipboard_entry", { id });
}

export function pasteClipboardEntry(
  id: number,
  options?: { plainTextOnly?: boolean; triggerPaste?: boolean | null }
): Promise<CommandReply> {
  return daemonRpc("paste_clipboard_entry", {
    id,
    plain_text_only: options?.plainTextOnly ?? false,
    trigger_paste: options?.triggerPaste ?? null,
  });
}

export function pinClipboardEntry(id: number, pinned?: boolean | null): Promise<CommandReply> {
  return daemonRpc("pin_clipboard_entry", {
    id,
    pinned: pinned ?? null,
  });
}

export function deleteClipboardEntry(id: number): Promise<CommandReply> {
  return daemonRpc("delete_clipboard_entry", { id });
}

export function clearClipboardHistory(includePinned = false): Promise<CommandReply> {
  return daemonRpc("clear_clipboard_history", { include_pinned: includePinned });
}

export function setClipboardHistoryConfig(config: ClipboardHistoryConfig): Promise<CommandReply> {
  return daemonRpc("set_clipboard_history_config", { config });
}

export function hideClipboardPopup(restoreFocus = true): Promise<void> {
  if (!isTauriRuntime()) return Promise.resolve();
  return invoke<void>("hide_clipboard_popup", { restoreFocus });
}

export function openClipboardPopup(): Promise<void> {
  if (!isTauriRuntime()) return Promise.resolve();
  return invoke<void>("open_clipboard_popup");
}

export function showClipboardPreview(entryId: number, rowTop: number): Promise<void> {
  if (!isTauriRuntime()) return Promise.resolve();
  return invoke<void>("show_clipboard_preview", { entryId, rowTop });
}

export function hideClipboardPreview(): Promise<void> {
  if (!isTauriRuntime()) return Promise.resolve();
  return invoke<void>("hide_clipboard_preview");
}

export function resizeClipboardPopup(height: number): Promise<void> {
  if (!isTauriRuntime()) return Promise.resolve();
  return invoke<void>("resize_clipboard_popup", { height });
}

export function resizeClipboardPreview(height: number): Promise<void> {
  if (!isTauriRuntime()) return Promise.resolve();
  return invoke<void>("resize_clipboard_preview", { height });
}

export function readClipboardImageDataUrl(path: string): Promise<string> {
  return invoke<string>("read_clipboard_image_data_url", { path });
}

export function openClipboardImage(path: string): Promise<void> {
  if (!isTauriRuntime()) return Promise.resolve();
  return invoke<void>("open_clipboard_image", { path });
}
