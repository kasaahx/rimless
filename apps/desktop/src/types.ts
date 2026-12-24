export type OsKind = "MacOS" | "Windows" | "Linux";
export type GestureMode = "off" | "multitouch" | "multitouch-dock";
export type PeerDirection = "bidirectional" | "outgoing-only" | "incoming-only";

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
  x_mm: number;
  y_mm: number;
}

export interface DisplayNode {
  host_id: string;
  display_id: string;
  name: string;
  primary: boolean;
  logical_rect: LogicalRect;
  dpi_scale: number;
  physical_mm: PhysicalSizeMm;
  canvas_origin_mm: CanvasPointMm;
}

export interface RemotePeerSummary {
  host_id: string;
  host_name: string;
  os: OsKind;
  sas_code: string;
  transport: string;
  interface_name?: string | null;
  direction: PeerDirection;
  last_heartbeat_rtt_us?: number | null;
  udp_datagrams_sent: number;
  udp_datagrams_received: number;
  udp_replay_drops: number;
  udp_auth_failures: number;
}

export interface DaemonStatusSnapshot {
  version: string;
  host_id: string;
  host_name: string;
  os: OsKind;
  fingerprint: string;
  accessibility_trusted: boolean;
  connected: boolean;
  remote_peer?: RemotePeerSummary | null;
  peers: RemotePeerSummary[];
  active_target_host_id?: string | null;
  transport?: string | null;
  interface_name?: string | null;
  control_state: string;
  cursor_locked: boolean;
  gesture_mode: GestureMode;
  direction: PeerDirection;
  edge_push_px: number;
  normalize_pointer_speed: boolean;
  last_heartbeat_rtt_us?: number | null;
  udp_datagrams_sent: number;
  udp_datagrams_received: number;
  udp_replay_drops: number;
  udp_auth_failures: number;
  displays: DisplayNode[];
  uptime_secs: number;
}

export interface CommandReply {
  snapshot?: DaemonStatusSnapshot | null;
  message?: string | null;
}
