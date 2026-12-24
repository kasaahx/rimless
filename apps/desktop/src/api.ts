import { invoke } from "@tauri-apps/api/core";
import type { CommandReply, DaemonStatusSnapshot, GestureMode, KeyRuleConfig } from "./types";

export const DEFAULT_KEY_RULES: KeyRuleConfig = {
  physical_remaps: {},
  mac_to_windows_remaps: {},
  windows_to_mac_remaps: {},
  swap_super_control_cross_os: true,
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

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

/** Realistic 3-host desk preview used only when viewing the UI outside Tauri (e.g. `pnpm dev` in browser). */
export const DEMO_SNAPSHOT: DaemonStatusSnapshot = {
  version: "0.1.0",
  host_id: "mac-studio-7a21c09e",
  host_name: "Mac Studio",
  os: "MacOS",
  fingerprint: "7a21c09e44b19c03",
  accessibility_trusted: true,
  connected: true,
  active_target_host_id: null,
  transport: "awdl",
  interface_name: "awdl0",
  control_state: "local",
  cursor_locked: false,
  gesture_mode: "multitouch",
  direction: "bidirectional",
  edge_push_px: 6,
  normalize_pointer_speed: true,
  last_heartbeat_rtt_us: 2410,
  udp_datagrams_sent: 18420,
  udp_datagrams_received: 9130,
  udp_replay_drops: 0,
  udp_auth_failures: 0,
  uptime_secs: 4215,
  key_rules: DEFAULT_KEY_RULES,
  peers: [
    {
      host_id: "macbook-air-3f8b11a2",
      host_name: "MacBook Air",
      os: "MacOS",
      sas_code: "482-910",
      transport: "awdl",
      interface_name: "awdl0",
      direction: "bidirectional",
      last_heartbeat_rtt_us: 2410,
      udp_datagrams_sent: 12110,
      udp_datagrams_received: 6420,
      udp_replay_drops: 0,
      udp_auth_failures: 0,
    },
    {
      host_id: "win-workstation-9c44e01b",
      host_name: "Win-PC",
      os: "Windows",
      sas_code: "739-204",
      transport: "ip",
      interface_name: "en0",
      direction: "bidirectional",
      last_heartbeat_rtt_us: 890,
      udp_datagrams_sent: 6310,
      udp_datagrams_received: 2710,
      udp_replay_drops: 0,
      udp_auth_failures: 0,
    },
  ],
  displays: [
    {
      host_id: "mac-studio-7a21c09e",
      display_id: "cg-1",
      name: "27\" Portrait Left",
      primary: false,
      logical_rect: { x: -1440, y: -560, width: 1440, height: 2560 },
      dpi_scale: 2.0,
      physical_mm: { width_mm: 336, height_mm: 597 },
      canvas_origin_mm: { x_mm: -336, y_mm: -130 },
    },
    {
      host_id: "mac-studio-7a21c09e",
      display_id: "cg-3",
      name: "27\" Studio Main",
      primary: true,
      logical_rect: { x: 0, y: 0, width: 2560, height: 1440 },
      dpi_scale: 2.0,
      physical_mm: { width_mm: 597, height_mm: 336 },
      canvas_origin_mm: { x_mm: 0, y_mm: 0 },
    },
    {
      host_id: "macbook-air-3f8b11a2",
      display_id: "cg-air",
      name: "Built-in Retina",
      primary: true,
      logical_rect: { x: 0, y: 0, width: 1470, height: 956 },
      dpi_scale: 2.0,
      physical_mm: { width_mm: 294, height_mm: 191 },
      canvas_origin_mm: { x_mm: 0, y_mm: 336 },
    },
    {
      host_id: "win-workstation-9c44e01b",
      display_id: "\\\\.\\DISPLAY1",
      name: "ASUS ProArt 27\"",
      primary: true,
      logical_rect: { x: 0, y: 0, width: 2560, height: 1440 },
      dpi_scale: 1.5,
      physical_mm: { width_mm: 597, height_mm: 336 },
      canvas_origin_mm: { x_mm: 597, y_mm: 0 },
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
  xMm: number,
  yMm: number
): Promise<CommandReply> {
  return invoke<CommandReply>("set_display_origin", {
    hostId,
    displayId,
    xMm,
    yMm,
  });
}

export async function setEdgePushPx(px: number): Promise<CommandReply> {
  return invoke<CommandReply>("set_edge_push_px", { px });
}

export async function setGestureMode(mode: GestureMode): Promise<CommandReply> {
  return invoke<CommandReply>("set_gesture_mode", { mode });
}

export async function setKeyRules(keyRules: KeyRuleConfig): Promise<CommandReply> {
  return invoke<CommandReply>("set_key_rules", { keyRules });
}

export async function startMeshDaemon(pairCode?: string): Promise<string> {
  return invoke<string>("start_daemon", { pairCode: pairCode ?? null });
}

export async function stopMeshDaemon(): Promise<CommandReply> {
  return invoke<CommandReply>("stop_daemon");
}

export async function requestAccessibility(): Promise<string> {
  return invoke<string>("request_accessibility");
}

export async function installAutostart(pairCode?: string): Promise<string> {
  return invoke<string>("install_autostart", { pairCode: pairCode ?? null });
}

export async function uninstallAutostart(): Promise<string> {
  return invoke<string>("uninstall_autostart");
}
