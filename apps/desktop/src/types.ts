export type OsKind = "MacOS" | "Windows" | "Linux";
export type GestureMode = "off" | "shortcut" | "continuous";
export type PeerDirection = "bidirectional" | "outgoing-only" | "incoming-only";

export interface UiPrefs {
  locale?: "zh" | "en" | null;
  theme: "auto" | "light" | "dark";
  check_updates: boolean;
}

export type GestureTrigger =
  | "swipe-left"
  | "swipe-right"
  | "swipe-up"
  | "swipe-down"
  | "show-desktop"
  | "launchpad"
  | "look-up"
  | "notification-center"
  | "smart-magnify";

export type GestureAction =
  | { kind: "default" }
  | { kind: "disabled" }
  | { kind: "chord"; chord: ChordSpec };

export interface GestureRuleConfig {
  mappings: Partial<Record<GestureTrigger, GestureAction>>;
}

export interface PeerInputOverride {
  key_rules?: KeyRuleConfig | null;
  pointer_speed?: number | null;
  mouse_wheel_scroll?: ScrollProfile | null;
  trackpad_scroll?: ScrollProfile | null;
  gesture_mode?: GestureMode | null;
  gesture_rules?: GestureRuleConfig | null;
}

export interface LogicalRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface PhysicalSizeMm {
  width_mm: number;
  height_mm: number;
}

export interface CanvasPointMm {
  x: number;
  y: number;
}

export interface DisplayNode {
  host_id: string;
  display_id: string;
  name: string;
  primary?: boolean;
  logical_rect: LogicalRect;
  dpi_scale: number;
  physical_mm: PhysicalSizeMm;
  canvas_origin_mm: CanvasPointMm;
  online?: boolean;
}

export type PeerPresence =
  | "incompatible"
  | "connected"
  | "pending"
  | "connecting"
  | "available"
  | "paused"
  | "remote_paused"
  | "offline";

export interface KnownPeerSummary {
  host_id: string;
  host_name: string;
  os: OsKind;
  protocol_version?: number | null;
  presence: PeerPresence | string;
  trusted: boolean;
  disabled?: boolean;
  remote_paused?: boolean;
  last_addr?: string | null;
  awdl_available?: boolean;
  key_changed?: boolean;
}

export interface RemotePeerSummary {
  host_id: string;
  host_name: string;
  os: OsKind;
  sas_code: string;
  transport: string;
  interface_name?: string | null;
  remote_addr?: string | null;
  direction: PeerDirection;
  has_input_override?: boolean;
  awaiting_approval?: boolean;
  remote_paused?: boolean;
  protocol_version?: number;
  supports_context_pull?: boolean;
  last_heartbeat_rtt_us?: number | null;
  udp_datagrams_sent: number;
  udp_datagrams_received: number;
  udp_replay_drops: number;
  udp_auth_failures: number;
}

export interface PendingPeerSummary {
  host_id: string;
  host_name: string;
  os: OsKind;
  sas_code: string;
  fingerprint: string;
  transport: string;
  remote_addr: string;
  key_changed: boolean;
  waiting_secs: number;
}

export interface LogEntrySummary {
  seq: number;
  timestamp_ms: number;
  last_timestamp_ms?: number | null;
  level: string;
  target: string;
  category?: string;
  peer_id?: string | null;
  repeat_count?: number;
  message: string;
}

export interface InputActivitySummary {
  seq: number;
  timestamp_ms: number;
  last_timestamp_ms?: number | null;
  kind: "mouse_move" | "scroll" | "mouse_button" | "key" | "gesture" | "crossing" | string;
  direction: "local" | "outgoing" | "incoming" | string;
  peer_host_id?: string | null;
  count: number;
  dx: number;
  dy: number;
  source?: string | null;
  raw_key?: string | null;
  mapped_keys?: string[];
  state?: string | null;
  rule_name?: string | null;
  foreground_app?: string | null;
  detail?: string | null;
}

export interface FileTransferSummary {
  transfer_id: number;
  peer_host_id: string;
  file_name: string;
  direction: string;
  transferred_bytes: number;
  total_bytes: number;
  status: string;
  saved_path?: string | null;
}

export type DirectionScope =
  | "any"
  | "cross-os"
  | "mac-to-windows"
  | "windows-to-mac"
  | "same-os";

export interface ModMask {
  ctrl: boolean;
  alt: boolean;
  shift: boolean;
  super_key: boolean;
}

export interface ChordSpec {
  mods: ModMask;
  key: string;
}

export interface ChordRule {
  id: string;
  name: string;
  enabled: boolean;
  direction: DirectionScope;
  trigger: ChordSpec;
  target: ChordSpec;
  app_filter: string[];
}

export type KeymapPresetMode = "by-name" | "by-position" | "custom";

export interface KeyRuleConfig {
  preset_mode: KeymapPresetMode;
  mac_to_windows_remaps: Record<string, string>;
  windows_to_mac_remaps: Record<string, string>;
  chord_rules: ChordRule[];
}

export interface HotkeyBinding {
  ctrl: boolean;
  alt: boolean;
  shift: boolean;
  super_key: boolean;
  key: string;
}

export interface HotkeysConfig {
  switch_host: HotkeyBinding;
  cursor_lock: HotkeyBinding;
  pause: HotkeyBinding;
  grab_context?: HotkeyBinding;
  clipboard_history?: HotkeyBinding;
}

export type ClipboardPopupPosition = "cursor" | "center";

export interface ClipboardHistoryConfig {
  enabled: boolean;
  max_entries: number;
  max_blob_mb: number;
  persist: boolean;
  auto_paste: boolean;
  popup_position?: ClipboardPopupPosition;
  hover_preview?: boolean;
  ignored_apps: string[];
}

export type ClipboardEntryKind = "text" | "html" | "image" | "files";

export interface ClipboardEntrySummary {
  id: number;
  kind: ClipboardEntryKind;
  preview: string;
  char_count?: number | null;
  line_count?: number | null;
  color_hex?: string | null;
  image_dims?: [number, number] | null;
  blob_path?: string | null;
  file_paths?: string[];
  byte_size: number;
  source_host_id: string;
  source_host_name: string;
  source_os: OsKind;
  source_app?: string | null;
  pinned: boolean;
  pin_slot?: number | null;
  copy_count?: number;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface ClipboardEntryDetail {
  summary: ClipboardEntrySummary;
  text?: string | null;
  has_html: boolean;
}

export interface ContextPullResult {
  peer_host_id: string;
  peer_host_name: string;
  peer_os: OsKind;
  app_id?: string | null;
  window_title?: string | null;
  display_id?: string | null;
  logical_rect?: LogicalRect | null;
  dpi_scale: number;
  mime?: string | null;
  byte_size: number;
  image_dims?: [number, number] | null;
  saved_path?: string | null;
  copied_to_clipboard: boolean;
  clipboard_entry_id?: number | null;
}

export interface ScrollProfile {
  invert_vertical: boolean;
  invert_horizontal: boolean;
  multiplier: number;
  pixels_per_line: number;
}

export type ClipboardMode = "off" | "bidirectional" | "send-only" | "receive-only";
export type CrossingModifier = "none" | "alt" | "ctrl" | "shift" | "super";

export interface DaemonStatusSnapshot {
  version: string;
  protocol_version?: number | null;
  manual_dial_issue?: {
    address: string;
    host_id?: string | null;
    remote_version: number | null;
    needs_pair_code?: boolean;
  } | null;
  host_id: string;
  host_name: string;
  os: OsKind;
  fingerprint: string;
  accessibility_trusted: boolean;
  input_monitoring_trusted?: boolean;
  screen_capture_trusted?: boolean;
  capture_active?: boolean;
  secure_input_active?: boolean;
  elevated?: boolean;
  connected: boolean;
  remote_peer?: RemotePeerSummary | null;
  peers: RemotePeerSummary[];
  pending_peers?: PendingPeerSummary[];
  known_peers?: KnownPeerSummary[];
  offline_displays?: DisplayNode[];
  layout_restored?: boolean;
  active_target_host_id?: string | null;
  active_source_host_id?: string | null;
  transport?: string | null;
  interface_name?: string | null;
  control_state: string;
  cursor_locked: boolean;
  paused?: boolean;
  auto_file_peers?: string[];
  auto_accept_file_peers?: string[];
  context_pull_peers?: string[];
  pending_incoming_files?: FileTransferSummary[];
  gesture_mode: GestureMode;
  gesture_rules?: GestureRuleConfig;
  edge_push_px: number;
  normalize_pointer_speed: boolean;
  pointer_speed?: number;
  last_heartbeat_rtt_us?: number | null;
  udp_datagrams_sent: number;
  udp_datagrams_received: number;
  udp_replay_drops: number;
  udp_auth_failures: number;
  displays: DisplayNode[];
  key_rules?: KeyRuleConfig;
  peer_overrides?: Record<string, PeerInputOverride>;
  peer_directions?: Record<string, PeerDirection>;
  active_foreground_app?: string | null;
  hotkeys?: HotkeysConfig;
  pair_code?: string;
  shake_to_recall?: boolean;
  prevent_fullscreen_crossing?: boolean;
  fullscreen_active?: boolean;
  mouse_wheel_scroll?: ScrollProfile;
  trackpad_scroll?: ScrollProfile;
  manual_peers?: string[];
  dead_corner_mm?: number;
  crossing_modifier?: CrossingModifier;
  clipboard_mode?: ClipboardMode;
  clipboard_max_mb?: number;
  clipboard_history?: ClipboardHistoryConfig;
  sync_lock_keys?: boolean;
  sync_screen_lock?: boolean;
  start_minimized?: boolean;
  ui?: UiPrefs;
  file_save_dir?: string;
  file_save_dir_custom?: boolean;
  awdl_enabled?: boolean;
  recent_transfers?: FileTransferSummary[];
  uptime_secs: number;
}

export interface CommandReply {
  snapshot?: DaemonStatusSnapshot | null;
  message?: string | null;
  logs?: LogEntrySummary[] | null;
  activity?: InputActivitySummary[] | null;
  diagnostics?: string | null;
  clipboard_history?: ClipboardEntrySummary[] | null;
  clipboard_entry?: ClipboardEntryDetail | null;
  context_pull?: ContextPullResult | null;
  cancelled?: boolean;
}
