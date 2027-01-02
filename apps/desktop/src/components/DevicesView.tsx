import React, { useMemo, useState } from "react";
import {
  AlertTriangle,
  ArrowLeft,
  ArrowLeftRight,
  ArrowRight,
  Camera,
  Check,
  Copy,
  Edit3,
  FileUp,
  FolderOpen,
  Globe,
  Keyboard,
  Laptop,
  LayoutGrid,
  Monitor,
  MousePointer2,
  Pause,
  Play,
  Plus,
  Radio,
  RefreshCw,
  ShieldAlert,
  Trash2,
  Wifi,
  X,
} from "lucide-react";
import { revealInFolder } from "../api";
import { COPY, type Locale } from "../i18n";
import type {
  DaemonStatusSnapshot,
  FileTransferSummary,
  KnownPeerSummary,
  OsKind,
  PeerDirection,
  PeerInputOverride,
  PendingPeerSummary,
  RemotePeerSummary,
} from "../types";
import {
  AppleSegmented,
  AppleSwitch,
  PageHeader,
  SettingsGroup,
  SettingsRow,
} from "./AppleControls";
import { buildHostNameMap, formatBytes, formatPairCode, normalizePairCode } from "../utils/format";
import { hasKeyboardOverride, hasPointerOverride } from "./ScopeBar";

interface DevicesViewProps {
  locale: Locale;
  snapshot: DaemonStatusSnapshot;
  highlightId: string | null;
  onSwitchHost: (targetHostId: string) => void;
  onSavePairCode: (code: string) => Promise<boolean>;
  onToggleAwdl: (enabled: boolean) => void;
  onRefreshDiscovery: () => Promise<boolean> | void;
  onConnectPeer: (
    addr: string,
    pairCode?: string | null,
    hostId?: string | null,
    label?: string
  ) => Promise<boolean>;
  onRemoveDirectAddr: (addr: string) => void;
  onApprovePeer: (hostId: string) => void;
  onRejectPeer: (hostId: string) => void;
  onRevokePeer: (hostId: string) => void;
  onPickAndSendFile: (targetHostId: string) => Promise<void> | void;
  onPullRemoteContext: (
    targetHostId: string,
    scope?: "active-window" | "display"
  ) => Promise<void> | void;
  onAcceptIncomingFile: (peerHostId: string, transferId: number) => void;
  onRejectIncomingFile: (peerHostId: string, transferId: number) => void;
  onSetFileSharing: (hostId: string | null, enabled: boolean) => void;
  onSetIncomingFileSharing: (hostId: string, enabled: boolean) => void;
  onSetContextPullPermission: (hostId: string, enabled: boolean) => void;
  onOpenScreenCapture: () => void;
  onSetPeerDirection: (hostId: string, direction: PeerDirection) => void;
  onSetPeerDisabled: (hostId: string, disabled: boolean) => void;
  onSetDeviceName: (hostId: string | null, displayName: string) => void;
  onOpenScopedInput: (section: "keyboard" | "pointer", hostId: string) => void;
  onGoToDisplays: () => void;
}

type UnifiedDeviceState =
  | "active"
  | "connected"
  | "awaiting_approval"
  | "pending"
  | "connecting"
  | "available"
  | "paused"
  | "remote_paused"
  | "offline"
  | "incompatible";

interface UnifiedDevice {
  host_id: string;
  host_name: string;
  os: OsKind;
  state: UnifiedDeviceState;
  direction: PeerDirection;
  remote?: RemotePeerSummary;
  pending?: PendingPeerSummary;
  known?: KnownPeerSummary;
  hasOverride: boolean;
  selectable: boolean;
}

function directionArrow(dir: PeerDirection) {
  if (dir === "outgoing-only") return <ArrowRight className="w-3.5 h-3.5" />;
  if (dir === "incoming-only") return <ArrowLeft className="w-3.5 h-3.5" />;
  return <ArrowLeftRight className="w-3.5 h-3.5" />;
}

export const DevicesView: React.FC<DevicesViewProps> = ({
  locale,
  snapshot,
  highlightId,
  onSwitchHost,
  onSavePairCode,
  onToggleAwdl,
  onRefreshDiscovery,
  onConnectPeer,
  onRemoveDirectAddr,
  onApprovePeer,
  onRejectPeer,
  onRevokePeer,
  onPickAndSendFile,
  onPullRemoteContext,
  onAcceptIncomingFile,
  onRejectIncomingFile,
  onSetFileSharing,
  onSetIncomingFileSharing,
  onSetContextPullPermission,
  onOpenScreenCapture,
  onSetPeerDirection,
  onSetPeerDisabled,
  onSetDeviceName,
  onOpenScopedInput,
  onGoToDisplays,
}) => {
  const t = COPY[locale];
  const zh = locale === "zh";
  const pendingPeers: PendingPeerSummary[] = snapshot.pending_peers ?? [];
  const knownPeers: KnownPeerSummary[] = snapshot.known_peers ?? [];
  const pendingIncoming: FileTransferSummary[] = snapshot.pending_incoming_files ?? [];
  const pendingIncomingKeys = useMemo(
    () => new Set(pendingIncoming.map((xf) => `${xf.peer_host_id}:${xf.transfer_id}`)),
    [pendingIncoming]
  );
  const recentTransfers: FileTransferSummary[] = useMemo(
    () =>
      (snapshot.recent_transfers ?? []).filter(
        (xf) =>
          !(
            xf.direction === "receive" &&
            xf.status === "awaiting_approval" &&
            pendingIncomingKeys.has(`${xf.peer_host_id}:${xf.transfer_id}`)
          )
      ),
    [snapshot.recent_transfers, pendingIncomingKeys]
  );
  const rawDialIssue = snapshot.manual_dial_issue;
  const [dismissedErrorKey, setDismissedErrorKey] = useState<string | null>(null);
  const dialIssue = useMemo(() => {
    if (!rawDialIssue) return null;
    if (
      rawDialIssue.host_id &&
      snapshot.peers.some((p) => p.host_id === rawDialIssue.host_id)
    ) {
      return null;
    }
    return rawDialIssue;
  }, [rawDialIssue, snapshot.peers]);
  const dialErrorKey =
    dialIssue && !dialIssue.needs_pair_code
      ? `${dialIssue.host_id ?? ""}:${dialIssue.address}:${dialIssue.remote_version ?? ""}`
      : null;
  const visibleDialError =
    dialIssue && !dialIssue.needs_pair_code && dialErrorKey !== dismissedErrorKey
      ? dialIssue
      : null;
  const dialIssueMessage = (issue: NonNullable<typeof visibleDialError>) =>
    issue.remote_version != null &&
    snapshot.protocol_version != null &&
    issue.remote_version !== snapshot.protocol_version
      ? zh
        ? `协议版本不一致（对方 v${issue.remote_version}，本机 v${snapshot.protocol_version}），请两边更新到同一版本。`
        : `Protocol mismatch (remote v${issue.remote_version}, local v${snapshot.protocol_version}). Update both computers.`
      : issue.host_id
      ? zh
        ? "连接失败，请确认对方 Rimless 正在运行且局域网或 AWDL 可达。"
        : "Connection failed. Check that Rimless is running on that device and LAN/AWDL is reachable."
      : zh
      ? "连接失败，请核对对方 IP、防火墙和 Rimless 运行状态。"
      : "Connection failed. Check IP, firewall, and Rimless status.";

  const autoFileOut = useMemo(
    () => new Set(snapshot.auto_file_peers ?? []),
    [snapshot.auto_file_peers]
  );
  const autoFileIn = useMemo(
    () => new Set(snapshot.auto_accept_file_peers ?? []),
    [snapshot.auto_accept_file_peers]
  );
  const contextPullAllowed = useMemo(
    () => new Set(snapshot.context_pull_peers ?? []),
    [snapshot.context_pull_peers]
  );

  // Split into two distinct views:
  // 1) `relationshipDevices`: paired/trusted computers + active pairing requests shown in the topology graph.
  // 2) `nearbyDevices`: passively discovered untrusted LAN/AWDL devices shown in their own list below,
  //    so transient discoveries or manual dials never pollute or jitter the connection graph.
  const { relationshipDevices, nearbyDevices } = useMemo<{
    relationshipDevices: UnifiedDevice[];
    nearbyDevices: UnifiedDevice[];
  }>(() => {
    const relationship: UnifiedDevice[] = [];
    const nearby: UnifiedDevice[] = [];
    const seen = new Set<string>();
    const overrides = snapshot.peer_overrides ?? {};
    const directions = snapshot.peer_directions ?? {};

    for (const p of pendingPeers) {
      seen.add(p.host_id);
      relationship.push({
        host_id: p.host_id,
        host_name: p.host_name,
        os: p.os,
        state: "pending",
        direction: directions[p.host_id] ?? "bidirectional",
        pending: p,
        hasOverride: false,
        selectable: false,
      });
    }

    for (const peer of snapshot.peers) {
      if (seen.has(peer.host_id)) continue;
      seen.add(peer.host_id);
      const isFocused =
        snapshot.active_target_host_id === peer.host_id ||
        snapshot.active_source_host_id === peer.host_id;
      const state: UnifiedDeviceState = peer.awaiting_approval
        ? "awaiting_approval"
        : peer.remote_paused
        ? "remote_paused"
        : isFocused
        ? "active"
        : "connected";
      relationship.push({
        host_id: peer.host_id,
        host_name: peer.host_name,
        os: peer.os,
        state,
        direction: peer.direction ?? directions[peer.host_id] ?? "bidirectional",
        remote: peer,
        known: knownPeers.find((k) => k.host_id === peer.host_id),
        hasOverride: Boolean(peer.has_input_override || overrides[peer.host_id]),
        selectable: !peer.awaiting_approval,
      });
    }

    for (const k of knownPeers) {
      if (seen.has(k.host_id)) continue;
      seen.add(k.host_id);
      if (k.trusted) {
        let state: UnifiedDeviceState = "offline";
        if (k.disabled || k.presence === "paused") state = "paused";
        else if (k.remote_paused || k.presence === "remote_paused") state = "remote_paused";
        else if (k.presence === "incompatible") state = "incompatible";
        else if (k.presence === "connecting") state = "connecting";
        else state = "offline";

        relationship.push({
          host_id: k.host_id,
          host_name: k.host_name,
          os: k.os,
          state,
          direction: directions[k.host_id] ?? "bidirectional",
          known: k,
          hasOverride: Boolean(overrides[k.host_id]),
          selectable: true,
        });
      } else {
        const state: UnifiedDeviceState =
          k.presence === "incompatible"
            ? "incompatible"
            : k.presence === "connecting"
            ? "connecting"
            : "available";
        nearby.push({
          host_id: k.host_id,
          host_name: k.host_name,
          os: k.os,
          state,
          direction: "bidirectional",
          known: k,
          hasOverride: false,
          selectable: false,
        });
      }
    }

    // Keep nearby list order stable regardless of connecting/available transitions.
    nearby.sort(
      (a, b) =>
        a.host_name.localeCompare(b.host_name) || a.host_id.localeCompare(b.host_id)
    );

    return { relationshipDevices: relationship, nearbyDevices: nearby };
  }, [
    pendingPeers,
    snapshot.peers,
    snapshot.active_target_host_id,
    snapshot.active_source_host_id,
    snapshot.peer_overrides,
    snapshot.peer_directions,
    knownPeers,
  ]);

  const selectableDevices = useMemo(
    () => relationshipDevices.filter((d) => d.selectable),
    [relationshipDevices]
  );

  const nearbyHostIds = useMemo(
    () => new Set(nearbyDevices.map((d) => d.host_id)),
    [nearbyDevices]
  );
  const visibleNearbyDialError =
    visibleDialError && visibleDialError.host_id && nearbyHostIds.has(visibleDialError.host_id)
      ? visibleDialError
      : null;
  const visibleRelationshipDialError =
    visibleDialError && visibleDialError.host_id && !nearbyHostIds.has(visibleDialError.host_id)
      ? visibleDialError
      : null;

  const [selectedHostId, setSelectedHostId] = useState<string | null>(
    () => snapshot.peers[0]?.host_id ?? null
  );

  const effectiveSelectedId =
    selectedHostId && selectableDevices.some((p) => p.host_id === selectedHostId)
      ? selectedHostId
      : selectableDevices[0]?.host_id ?? null;

  const selectedPeer =
    selectableDevices.find((p) => p.host_id === effectiveSelectedId) ?? null;

  const currentCode = snapshot.pair_code ?? "";
  const [copied, setCopied] = useState(false);
  const [editingCode, setEditingCode] = useState(false);
  const [draftCode, setDraftCode] = useState(currentCode);
  const [manualIp, setManualIp] = useState("");
  const [remoteCodeTarget, setRemoteCodeTarget] = useState<{
    addr: string;
    hostId?: string | null;
    label: string;
  } | null>(null);
  const [remoteCodeInput, setRemoteCodeInput] = useState("");
  const [remoteCodeRetryError, setRemoteCodeRetryError] = useState(false);
  const [dismissedDialKey, setDismissedDialKey] = useState<string | null>(null);
  const [renamingTarget, setRenamingTarget] = useState<string | null>(null); // "local" or peer host_id
  const [renameDraft, setRenameDraft] = useState("");
  const [confirmRevokeId, setConfirmRevokeId] = useState<string | null>(null);
  const [sendingFileTo, setSendingFileTo] = useState<string | null>(null);
  const [grabbingFrom, setGrabbingFrom] = useState<string | null>(null);
  const [refreshingDiscovery, setRefreshingDiscovery] = useState(false);

  const peerNameMap = useMemo(
    () => buildHostNameMap(snapshot, snapshot.host_name || "Local"),
    [snapshot]
  );

  const dialIssueKey = dialIssue ? dialIssue.host_id ?? dialIssue.address : null;
  const activePairPrompt =
    remoteCodeTarget ??
    (dialIssue?.needs_pair_code && dialIssueKey && dialIssueKey !== dismissedDialKey
      ? {
          addr: dialIssue.host_id ? "" : dialIssue.address,
          hostId: dialIssue.host_id ?? null,
          label: dialIssue.address,
        }
      : null);

  const handleRandomizeCode = () => {
    const arr = new Uint32Array(1);
    window.crypto.getRandomValues(arr);
    const next = String(arr[0] % 1_000_000).padStart(6, "0");
    onSavePairCode(next);
  };

  const handleSubmitRemotePairCode = (e: React.FormEvent) => {
    e.preventDefault();
    const code = normalizePairCode(remoteCodeInput);
    if (!activePairPrompt || !code) return;
    const { addr, hostId, label } = activePairPrompt;
    setRemoteCodeTarget(null);
    setRemoteCodeRetryError(true);
    // Keep dismissedDialKey clear so a mistyped code re-prompts cleanly when dial_issue updates.
    setDismissedDialKey(null);
    setRemoteCodeInput("");
    void onConnectPeer(addr, code, hostId, label);
  };

  const startRename = (target: "local" | string, currentName: string) => {
    setRenamingTarget(target);
    setRenameDraft(currentName);
  };

  const commitRename = () => {
    if (!renamingTarget) return;
    onSetDeviceName(renamingTarget === "local" ? null : renamingTarget, renameDraft.trim());
    setRenamingTarget(null);
  };

  const hl = (id: string) => (highlightId === id ? "setting-highlight" : "");

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(currentCode);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      // ignore
    }
  };

  const handleSaveCode = async () => {
    const code = normalizePairCode(draftCode);
    if (code && await onSavePairCode(code)) setEditingCode(false);
  };

  const handleConnectSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = manualIp.trim();
    if (!trimmed) return;
    setRemoteCodeRetryError(false);
    setDismissedDialKey(null);
    if (await onConnectPeer(trimmed)) setManualIp((value) => value.trim() === trimmed ? "" : value);
  };

  const selectedOverride: PeerInputOverride | null =
    (selectedPeer && snapshot.peer_overrides?.[selectedPeer.host_id]) || null;

  const renderTransferStatus = (xf: FileTransferSummary) => {
    const s = xf.status;
    if (s === "completed")
      return {
        label: t.devices.transferStatusCompleted,
        tone: "bg-[var(--green-soft)] text-[var(--green)]",
      };
    if (s === "awaiting_approval")
      return {
        label:
          xf.direction === "receive"
            ? t.devices.transferStatusPendingLocal
            : t.devices.transferStatusAwaiting,
        tone: "bg-[var(--amber-soft)] text-[var(--amber)]",
      };
    if (s === "sending" || s === "in_progress") {
      const pct =
        xf.total_bytes > 0 ? Math.min(100, Math.round((xf.transferred_bytes / xf.total_bytes) * 100)) : 0;
      return {
        label: `${
          s === "sending" ? t.devices.transferStatusSending : t.devices.transferStatusReceiving
        } ${pct}%`,
        tone: "bg-[var(--accent-soft)] text-[var(--accent)]",
      };
    }
    if (s.startsWith("aborted"))
      return {
        label: t.devices.transferStatusAborted,
        tone: "bg-[var(--amber-soft)] text-[var(--amber)]",
      };
    return {
      label: t.devices.transferStatusFailed,
      tone: "bg-[var(--red-soft)] text-[var(--red)]",
    };
  };

  const cardSurfaceForState = (state: UnifiedDeviceState, selected: boolean) => {
    const ring = selected ? "ring-2 ring-[var(--accent)]" : "";
    switch (state) {
      case "active":
        return `bg-blue-500/12 dark:bg-blue-500/20 border-blue-500/45 ${ring}`;
      case "connected":
        return `bg-emerald-500/10 dark:bg-emerald-500/16 border-emerald-500/35 ${ring}`;
      case "awaiting_approval":
      case "pending":
        return `bg-amber-500/10 dark:bg-amber-500/16 border-amber-500/40 ${ring}`;
      case "incompatible":
        return `bg-red-500/8 dark:bg-red-500/15 border-red-500/35 ${ring}`;
      case "connecting":
      case "available":
        return `bg-[var(--bg-card)] border-[var(--border-strong)] ${ring}`;
      case "paused":
      case "remote_paused":
        return `bg-amber-500/7 dark:bg-amber-500/12 border-amber-500/30 ${ring}`;
      case "offline":
      default:
        return `bg-[var(--bg-input)] border-[var(--border-hairline)] ${ring}`;
    }
  };

  const stateBadge = (dev: UnifiedDevice) => {
    switch (dev.state) {
      case "active":
        return (
          <span className="text-[10.5px] font-semibold px-2 py-0.5 rounded-full bg-blue-600 text-white">
            {snapshot.active_source_host_id === dev.host_id
              ? zh
                ? "正控制本机"
                : "Controlling Us"
              : t.status.activeNow}
          </span>
        );
      case "connected":
        return (
          <span className="text-[10.5px] font-medium px-2 py-0.5 rounded-full bg-emerald-600/15 dark:bg-emerald-400/20 text-emerald-700 dark:text-emerald-300">
            {zh ? "在线" : "Online"}
          </span>
        );
      case "pending":
        return (
          <span className="text-[10.5px] font-semibold px-2 py-0.5 rounded-full bg-amber-600/15 dark:bg-amber-400/20 text-amber-700 dark:text-amber-300">
            {zh ? "待确认" : "Pending"}
          </span>
        );
      case "awaiting_approval":
        return (
          <span className="text-[10.5px] font-semibold px-2 py-0.5 rounded-full bg-amber-600/15 dark:bg-amber-400/20 text-amber-700 dark:text-amber-300">
            {zh ? "等待对方确认" : "Awaiting Approval"}
          </span>
        );
      case "connecting":
        return (
          <span className="text-[10.5px] font-medium px-2 py-0.5 rounded-full bg-[var(--accent-soft)] text-[var(--accent)]">
            {t.devices.statusConnecting}
          </span>
        );
      case "available":
        return (
          <span className="text-[10.5px] font-medium px-2 py-0.5 rounded-full bg-[var(--bg-input)] text-[var(--text-secondary)]">
            {zh ? "附近发现" : "Nearby"}
          </span>
        );
      case "incompatible":
        return (
          <span className="text-[10.5px] font-medium px-2 py-0.5 rounded-full bg-[var(--red-soft)] text-[var(--red)]">
            {zh ? "协议不兼容" : "Incompatible"}
          </span>
        );
      case "paused":
        return (
          <span className="text-[10.5px] font-medium px-2 py-0.5 rounded-full bg-amber-600/15 dark:bg-amber-400/20 text-amber-700 dark:text-amber-300">
            {zh ? "已暂停" : "Paused"}
          </span>
        );
      case "remote_paused":
        return (
          <span className="text-[10.5px] font-medium px-2 py-0.5 rounded-full bg-amber-600/15 dark:bg-amber-400/20 text-amber-700 dark:text-amber-300">
            {zh ? "对方已暂停" : "Paused by Peer"}
          </span>
        );
      case "offline":
      default:
        return (
          <span className="text-[10.5px] font-medium px-2 py-0.5 rounded-full bg-black/8 dark:bg-white/10 text-[var(--text-secondary)]">
            {t.devices.statusOffline}
          </span>
        );
    }
  };

  return (
    <div className="max-w-[920px] mx-auto space-y-5 pb-8">
      <PageHeader title={t.devices.title} subtitle={t.devices.subtitle} />

      {/* 1. Unified Top Connection Setup Card: Row 1 Pair Code, Row 2 Manual IP, Row 3 AWDL */}
      <div id="setting-pair-code" className={hl("setting-pair-code")}>
        <SettingsGroup title={zh ? "配对与直连" : "Pairing & Direct Link"}>
          {/* Row 1: One-time / Auto-discovery Pairing Code */}
          <div className="px-4 py-3 flex flex-wrap items-center justify-between gap-3">
            <div className="min-w-0">
              <div className="text-[13px] font-medium text-[var(--text-primary)]">
                {t.devices.pairCodeTitle}
              </div>
              <div className="text-[11.5px] text-[var(--text-secondary)] mt-0.5">
                {zh
                  ? "仅用于首次配对或同码自动发现；已信任设备由密钥自动重连，改码不掉线"
                  : "Used for first-time pairing or same-code discovery; trusted peers reconnect by X25519 key"}
              </div>
            </div>

            {!editingCode ? (
              <div className="flex flex-wrap items-center gap-1.5 shrink-0">
                <span className="rounded-lg bg-[var(--bg-input)] border border-[var(--border-hairline)] px-3 py-1 font-mono text-[16px] font-semibold tracking-[0.16em] text-[var(--text-primary)]">
                  {formatPairCode(currentCode) || "—"}
                </span>
                <button
                  type="button"
                  disabled={!currentCode}
                  onClick={handleCopy}
                  className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-primary)] text-[11.5px] font-medium px-2.5 py-1.5 transition cursor-pointer"
                >
                  {copied ? (
                    <Check className="w-3.5 h-3.5 text-[var(--green)]" />
                  ) : (
                    <Copy className="w-3.5 h-3.5" />
                  )}
                  {copied ? t.devices.copied : t.devices.copy}
                </button>
                <button
                  type="button"
                  onClick={handleRandomizeCode}
                  className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-primary)] text-[11.5px] font-medium px-2.5 py-1.5 transition cursor-pointer"
                >
                  <RefreshCw className="w-3.5 h-3.5 text-[var(--text-secondary)]" />
                  {zh ? "随机生成" : "Randomize"}
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setDraftCode(currentCode);
                    setEditingCode(true);
                  }}
                  className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-secondary)] hover:text-[var(--text-primary)] text-[11.5px] font-medium px-2.5 py-1.5 transition cursor-pointer"
                >
                  <Edit3 className="w-3.5 h-3.5" />
                  {t.devices.edit}
                </button>
              </div>
            ) : (
              <div className="flex items-center gap-1.5 shrink-0">
                <input
                  type="text"
                  autoCapitalize="none" autoCorrect="off" spellCheck={false}
                  value={draftCode}
                  onChange={(e) => setDraftCode(e.target.value)}
                  maxLength={32}
                  autoFocus
                  placeholder="ABC123"
                  onKeyDown={(e) => {
                    if (e.key === "Enter") handleSaveCode();
                    if (e.key === "Escape") setEditingCode(false);
                  }}
                  className="w-32 rounded-md bg-[var(--bg-input)] border border-[var(--accent)] px-2.5 py-1 font-mono text-[14px] font-semibold tracking-widest text-[var(--text-primary)] focus:outline-none"
                />
                <button
                  type="button"
                  disabled={!normalizePairCode(draftCode)}
                  onClick={handleSaveCode}
                  className="rounded-md bg-[var(--accent)] disabled:opacity-40 text-white text-[11.5px] font-medium px-2.5 py-1.5 cursor-pointer"
                >
                  {t.devices.saveApply}
                </button>
                <button
                  type="button"
                  onClick={() => setEditingCode(false)}
                  className="rounded-md bg-[var(--bg-input)] text-[var(--text-secondary)] text-[11.5px] font-medium px-2.5 py-1.5 cursor-pointer"
                >
                  {t.devices.cancel}
                </button>
              </div>
            )}
          </div>

          {/* Row 2: Manual IP Connect (separate clean row!) */}
          <div id="setting-manual-ip" className={`px-4 py-3 space-y-2 ${hl("setting-manual-ip")}`}>
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-[12.5px] font-medium text-[var(--text-primary)]">
                {t.devices.manualTitle}
              </span>
              <span className="text-[11px] text-[var(--text-tertiary)]">
                {zh
                  ? "若对方配对码不同，会自动弹窗提示输入对方配对码完成一次性建联"
                  : "If pairing codes differ, you will be prompted for the remote device's code"}
              </span>
            </div>
            <form onSubmit={handleConnectSubmit} className="flex items-center gap-2">
              <div className="relative flex-1">
                <Globe className="w-3.5 h-3.5 text-[var(--text-tertiary)] absolute left-2.5 top-1/2 -translate-y-1/2" />
                <input
                  type="text"
                  value={manualIp}
                  onChange={(e) => setManualIp(e.target.value)}
                  placeholder={t.devices.manualPlaceholder}
                  className="w-full rounded-md bg-[var(--bg-input)] border border-[var(--border-hairline)] focus:border-[var(--accent)] pl-8 pr-2.5 py-1.5 text-[12px] text-[var(--text-primary)] placeholder:text-[var(--text-tertiary)] focus:outline-none"
                />
              </div>
              <button
                type="submit"
                disabled={!manualIp.trim()}
                className="inline-flex items-center gap-1 rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] disabled:opacity-40 text-white text-[12px] font-medium px-3.5 py-1.5 transition cursor-pointer shrink-0"
              >
                <Plus className="w-3.5 h-3.5" />
                {t.devices.connectBtn}
              </button>
            </form>
            {visibleDialError && !visibleDialError.host_id && (
              <div
                role="alert"
                className="flex items-center justify-between gap-2 text-[11.5px] text-[var(--amber)]"
              >
                <span>
                  {visibleDialError.address} · {dialIssueMessage(visibleDialError)}
                </span>
                <button
                  type="button"
                  onClick={() => setDismissedErrorKey(dialErrorKey)}
                  className="p-0.5 rounded hover:bg-[var(--amber-soft)] text-[var(--amber)] cursor-pointer shrink-0"
                  title={zh ? "关闭提示" : "Dismiss"}
                >
                  <X className="w-3.5 h-3.5" />
                </button>
              </div>
            )}
            {snapshot.manual_peers && snapshot.manual_peers.length > 0 && (
              <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
                <span className="text-[var(--text-tertiary)]">{t.devices.savedManual}:</span>
                {snapshot.manual_peers.map((addr) => (
                  <span
                    key={addr}
                    className="inline-flex items-center rounded bg-[var(--bg-input)] border border-[var(--border-hairline)] overflow-hidden"
                  >
                    <button
                      type="button"
                      onClick={() => {
                        setDismissedDialKey(null);
                        onConnectPeer(addr);
                      }}
                      className="font-mono px-1.5 py-0.5 hover:bg-[var(--accent-soft)] hover:text-[var(--accent)] text-[var(--text-primary)] transition cursor-pointer"
                    >
                      {addr}
                    </button>
                    <button
                      type="button"
                      title={zh ? "删除已保存地址" : "Remove saved address"}
                      onClick={() => onRemoveDirectAddr(addr)}
                      className="px-1 py-0.5 text-[var(--text-tertiary)] hover:text-[var(--red)] hover:bg-[var(--red-soft)] transition cursor-pointer"
                    >
                      <X className="w-3 h-3" />
                    </button>
                  </span>
                ))}
              </div>
            )}
          </div>

          {snapshot.os === "MacOS" && (
            <div id="setting-awdl" className={hl("setting-awdl")}>
              <SettingsRow
                icon={<Radio className="w-4 h-4" />}
                title={t.devices.awdlTitle}
                description={t.devices.awdlDesc}
                right={
                  <AppleSwitch checked={Boolean(snapshot.awdl_enabled)} onChange={onToggleAwdl} />
                }
              />
            </div>
          )}
        </SettingsGroup>
      </div>

      {/* 2. Connected & Trusted Device Connection Graph (never polluted by unpaired discoveries) */}
      <div id="setting-connected-devices" className={hl("setting-connected-devices")}>
        <SettingsGroup title={t.devices.topologyTitle} subtitle={t.devices.topologyHint}>
          {visibleRelationshipDialError && (
            <div
              role="alert"
              className="px-4 py-2 bg-[var(--amber-soft)] border-b border-[var(--amber)]/25 flex items-center justify-between gap-2 text-[11.5px] text-[var(--amber)]"
            >
              <span>
                {visibleRelationshipDialError.address} · {dialIssueMessage(visibleRelationshipDialError)}
              </span>
              <button
                type="button"
                onClick={() => setDismissedErrorKey(dialErrorKey)}
                className="p-0.5 rounded hover:bg-[var(--amber)]/15 text-[var(--amber)] cursor-pointer shrink-0"
                title={zh ? "关闭提示" : "Dismiss"}
              >
                <X className="w-3.5 h-3.5" />
              </button>
            </div>
          )}
          {relationshipDevices.length === 0 ? (
            <div className="p-6 flex flex-col items-center text-center space-y-2">
              <div className="w-9 h-9 rounded-full bg-[var(--bg-input)] flex items-center justify-center text-[var(--text-secondary)]">
                <Radio className="w-4 h-4" />
              </div>
              <div className="text-[13.5px] font-medium text-[var(--text-primary)]">
                {t.devices.noDevicesTitle}
              </div>
              <p className="text-[12px] text-[var(--text-secondary)] max-w-[440px]">
                {nearbyDevices.length > 0
                  ? zh
                    ? `已在下方「附近发现」找到 ${nearbyDevices.length} 台设备，点击「连接」即可配对。`
                    : `Found ${nearbyDevices.length} nearby ${nearbyDevices.length === 1 ? "computer" : "computers"} below — click Connect to pair.`
                  : t.devices.noDevicesDesc}
              </p>
            </div>
          ) : (
            <div className="p-4 bg-[var(--bg-card-subtle)]">
              <div className="flex flex-col md:flex-row items-stretch md:items-center gap-3 md:gap-0">
                {/* Local Host Hub Card (Hostname first, clean) */}
                <div
                  className={`md:w-[196px] shrink-0 rounded-xl border p-3.5 space-y-1.5 ${
                    !snapshot.active_target_host_id && !snapshot.active_source_host_id
                      ? "bg-blue-500/10 dark:bg-blue-500/18 border-blue-500/40"
                      : "bg-[var(--bg-card)] border-[var(--border-strong)]"
                  }`}
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="inline-flex items-center gap-1.5 text-[11px] font-semibold text-[var(--accent)]">
                      <span className="w-1.5 h-1.5 rounded-full bg-[var(--accent)]" />
                      {zh ? "本机" : "This Device"}
                    </span>
                    <span className="text-[10.5px] font-mono text-[var(--text-secondary)]">
                      {snapshot.os === "MacOS" ? "macOS" : snapshot.os}
                    </span>
                  </div>
                  <div className="flex items-center justify-between gap-2 text-[13.5px] font-semibold text-[var(--text-primary)]">
                    <div className="flex items-center gap-2 min-w-0">
                      {snapshot.os === "MacOS" ? (
                        <Laptop className="w-4 h-4 text-[var(--text-secondary)] shrink-0" />
                      ) : (
                        <Monitor className="w-4 h-4 text-[var(--text-secondary)] shrink-0" />
                      )}
                      {renamingTarget === "local" ? (
                        <input
                          type="text"
                          value={renameDraft}
                          autoFocus
                          onChange={(e) => setRenameDraft(e.target.value)}
                          onBlur={commitRename}
                          onKeyDown={(e) => {
                            if (e.key === "Enter") commitRename();
                            if (e.key === "Escape") setRenamingTarget(null);
                          }}
                          placeholder={zh ? "留空恢复主机名" : "Empty = hostname"}
                          className="w-full rounded border border-[var(--accent)] bg-[var(--bg-card)] px-1.5 py-0.5 text-[12px] font-medium focus:outline-none"
                        />
                      ) : (
                        <span className="truncate">{snapshot.host_name || "Rimless"}</span>
                      )}
                    </div>
                    {renamingTarget !== "local" && (
                      <button
                        type="button"
                        title={zh ? "自定义本机名称" : "Rename this device"}
                        onClick={() => startRename("local", snapshot.host_name || "")}
                        className="p-1 rounded text-[var(--text-tertiary)] hover:text-[var(--text-primary)] hover:bg-black/5 dark:hover:bg-white/5 cursor-pointer shrink-0"
                      >
                        <Edit3 className="w-3 h-3" />
                      </button>
                    )}
                  </div>
                  <div className="text-[11px] text-[var(--text-secondary)]">
                    {snapshot.control_state === "sending"
                      ? zh
                        ? "正在控制远端"
                        : "Sending control"
                      : snapshot.control_state === "receiving"
                      ? zh
                        ? "正在接收控制"
                        : "Receiving control"
                      : zh
                      ? "本地焦点活跃"
                      : "Local focus"}
                  </div>
                </div>

                {/* Stem leaving the exact vertical midpoint of the Local Host Card */}
                <div className="hidden md:block w-5 h-[1px] bg-[var(--border-strong)] shrink-0" />

                {/* All Relationship Peer Nodes connected via orthogonal rounded tree branches */}
                <div className="flex-1 min-w-0">
                  {relationshipDevices.map((dev, idx) => {
                    const isFirst = idx === 0;
                    const isLast = idx === relationshipDevices.length - 1;
                    const hasMultiple = relationshipDevices.length > 1;
                    const selected = dev.selectable && dev.host_id === effectiveSelectedId;
                    const rttMs =
                      dev.remote?.last_heartbeat_rtt_us != null
                        ? dev.remote.last_heartbeat_rtt_us / 1000
                        : null;
                    const linkLabel =
                      dev.state === "awaiting_approval"
                        ? zh
                          ? "等待确认"
                          : "Awaiting"
                        : dev.state === "remote_paused"
                        ? zh
                          ? "对方已暂停"
                          : "Remote Paused"
                        : dev.remote
                        ? dev.remote.transport.toLowerCase().includes("awdl")
                          ? t.devices.linkAwdl
                          : t.devices.linkLan
                        : dev.state === "pending"
                        ? zh
                          ? "请求配对"
                          : "Pairing"
                        : dev.state === "paused"
                        ? zh
                          ? "已暂停"
                          : "Paused"
                        : dev.state === "offline"
                        ? zh
                          ? "离线"
                          : "Offline"
                        : dev.state === "connecting"
                        ? zh
                          ? "连接中"
                          : "Linking"
                        : dev.known?.awdl_available && !dev.known?.last_addr
                        ? t.devices.linkAwdl
                        : zh
                        ? "局域网"
                        : "LAN";

                    const isOnline = dev.state === "active" || dev.state === "connected";

                    return (
                      <div key={dev.host_id} className="flex items-stretch">
                        {/* Orthogonal rounded branch connecting the local trunk to this peer row */}
                        {hasMultiple && (
                          <div className="hidden md:block relative w-5 shrink-0">
                            {isFirst && (
                              <div className="absolute left-0 top-1/2 bottom-0 right-0 border-l border-t border-[var(--border-strong)] rounded-tl-lg" />
                            )}
                            {isLast && (
                              <div className="absolute left-0 top-0 bottom-1/2 right-0 border-l border-b border-[var(--border-strong)] rounded-bl-lg" />
                            )}
                            {!isFirst && !isLast && (
                              <>
                                <div className="absolute left-0 top-0 bottom-0 border-l border-[var(--border-strong)]" />
                                <div className="absolute left-0 top-1/2 right-0 border-t border-[var(--border-strong)]" />
                              </>
                            )}
                          </div>
                        )}

                        <div
                          className={`flex-1 min-w-0 flex items-center gap-0 ${
                            hasMultiple ? "py-1.5" : ""
                          }`}
                        >
                          {/* Link Pill: ONLY place showing direction arrow + transport + latency */}
                          <div className="hidden sm:flex items-center shrink-0 w-[144px]">
                            <div
                              className={`h-[1px] flex-1 ${
                                isOnline
                                  ? "bg-[var(--border-strong)]"
                                  : "border-t border-dashed border-[var(--border-strong)]"
                              }`}
                            />
                            <span
                              className={`inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[10.5px] font-mono mx-1 ${
                                isOnline
                                  ? "border-[var(--border-strong)] bg-[var(--bg-card)] text-[var(--text-primary)]"
                                  : "border-[var(--border-hairline)] bg-[var(--bg-input)] text-[var(--text-secondary)]"
                              }`}
                            >
                              {isOnline && directionArrow(dev.direction)}
                              <span>{linkLabel}</span>
                              {rttMs != null && (
                                <span className="text-[var(--text-tertiary)]">
                                  {rttMs < 1 ? "<1ms" : `${rttMs.toFixed(1)}ms`}
                                </span>
                              )}
                            </span>
                            <div
                              className={`h-[1px] flex-1 ${
                                isOnline
                                  ? "bg-[var(--border-strong)]"
                                  : "border-t border-dashed border-[var(--border-strong)]"
                              }`}
                            />
                          </div>

                          {/* Clean Peer Card (no redundant direction, no long IP!) */}
                          <div
                            role={dev.selectable ? "button" : undefined}
                            tabIndex={dev.selectable ? 0 : undefined}
                            onClick={() => {
                              if (dev.selectable) setSelectedHostId(dev.host_id);
                            }}
                            onKeyDown={(e) => {
                              if (dev.selectable && (e.key === "Enter" || e.key === " ")) {
                                e.preventDefault();
                                setSelectedHostId(dev.host_id);
                              }
                            }}
                            className={`flex-1 min-w-0 rounded-xl border px-3.5 py-2.5 transition flex items-center justify-between gap-3 ${
                              dev.selectable ? "cursor-pointer" : ""
                            } ${cardSurfaceForState(dev.state, selected)}`}
                          >
                          <div className="flex items-center gap-2.5 min-w-0">
                            <div className="w-8 h-8 rounded-lg bg-[var(--bg-card)]/80 border border-[var(--border-hairline)] flex items-center justify-center text-[var(--text-primary)] shrink-0">
                              {dev.state === "pending" ? (
                                <ShieldAlert className="w-4 h-4 text-[var(--amber)]" />
                              ) : dev.state === "incompatible" ? (
                                <AlertTriangle className="w-4 h-4 text-[var(--red)]" />
                              ) : dev.os === "MacOS" ? (
                                <Laptop className="w-4 h-4" />
                              ) : (
                                <Monitor className="w-4 h-4" />
                              )}
                            </div>

                            <div className="min-w-0">
                              <div className="flex items-center gap-2 flex-wrap">
                                <span className="text-[13px] font-semibold text-[var(--text-primary)] truncate">
                                  {dev.host_name}
                                </span>
                                {stateBadge(dev)}
                                {dev.hasOverride && (
                                  <span className="text-[10px] font-medium px-1.5 py-0.2 rounded bg-[var(--bg-card)] border border-[var(--border-hairline)] text-[var(--text-secondary)]">
                                    {zh ? "已自定义" : "Custom Input"}
                                  </span>
                                )}
                              </div>
                              <div className="flex items-center gap-2 text-[11px] text-[var(--text-secondary)] mt-0.5">
                                <span>{dev.os === "MacOS" ? "macOS" : dev.os}</span>
                                {dev.pending && (
                                  <>
                                    <span>·</span>
                                    <span className="font-mono font-medium text-[var(--text-primary)]">
                                      {t.devices.securityCodeLabel}{" "}
                                      {formatPairCode(dev.pending.sas_code)}
                                    </span>
                                    {dev.pending.key_changed && (
                                      <span className="text-[var(--red)] font-medium">
                                        {t.devices.keyChangedWarn}
                                      </span>
                                    )}
                                  </>
                                )}
                                {dev.state === "awaiting_approval" && dev.remote && (
                                  <>
                                    <span>·</span>
                                    <span className="font-mono font-medium text-[var(--text-primary)]">
                                      {t.devices.securityCodeLabel}{" "}
                                      {formatPairCode(dev.remote.sas_code)}
                                    </span>
                                    <span>
                                      {zh ? "请在对方设备上点击允许" : "Approve on that computer"}
                                    </span>
                                  </>
                                )}
                                {dev.state === "remote_paused" && (
                                  <>
                                    <span>·</span>
                                    <span>
                                      {zh ? "对方已暂停与本机共享" : "Sharing paused on that computer"}
                                    </span>
                                  </>
                                )}
                                {dev.state === "offline" && dev.known?.trusted && (
                                  <>
                                    <span>·</span>
                                    <span className="text-[var(--text-tertiary)]">
                                      {zh ? "上线后自动重连" : "Auto-reconnects when online"}
                                    </span>
                                  </>
                                )}
                                {dev.state === "incompatible" && (
                                  <>
                                    <span>·</span>
                                    <span className="text-[var(--red)]">
                                      {zh
                                        ? `对方协议 v${dev.known?.protocol_version ?? "?"}，本机 v${
                                            snapshot.protocol_version ?? "?"
                                          }`
                                        : `Remote v${dev.known?.protocol_version ?? "?"}, local v${
                                            snapshot.protocol_version ?? "?"
                                          }`}
                                    </span>
                                  </>
                                )}
                              </div>
                            </div>
                          </div>

                          {/* Contextual inline actions for pending / selectable */}
                          <div className="flex items-center gap-1.5 shrink-0">
                            {dev.state === "pending" && (
                              <>
                                <button
                                  type="button"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    onRejectPeer(dev.host_id);
                                  }}
                                  className="inline-flex items-center gap-1 rounded-md border border-[var(--border-strong)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-primary)] text-[11.5px] font-medium px-2.5 py-1 cursor-pointer"
                                >
                                  <X className="w-3 h-3" />
                                  {t.devices.rejectBtn}
                                </button>
                                <button
                                  type="button"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    onApprovePeer(dev.host_id);
                                  }}
                                  className="inline-flex items-center gap-1 rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[11.5px] font-medium px-3 py-1 cursor-pointer"
                                >
                                  <Check className="w-3 h-3" />
                                  {t.devices.approveBtn}
                                </button>
                              </>
                            )}
                            {dev.selectable && (
                              <span className="text-[11px] font-medium text-[var(--text-secondary)]">
                                {selected ? (zh ? "已选中" : "Selected") : zh ? "详情" : "Details"}
                              </span>
                            )}
                          </div>
                          </div>
                        </div>
                      </div>
                    );
                  })}
                </div>
              </div>
            </div>
          )}

          {/* Selected Device Link Telemetry Strip — concise 3-column summary */}
          {selectedPeer && (
            <div className="px-4 py-2.5 grid grid-cols-3 gap-3 text-[11.5px] bg-[var(--bg-card)] border-t border-[var(--border-hairline)]">
              <div>
                <div className="text-[var(--text-tertiary)]">
                  {selectedPeer.host_name} · {zh ? "通信方式" : "Transport"}
                </div>
                <div className="font-mono text-[var(--text-primary)] mt-0.5 flex items-center gap-1">
                  <Wifi className="w-3 h-3 text-[var(--text-secondary)]" />
                  {selectedPeer.state === "remote_paused"
                    ? zh
                      ? "对方已暂停"
                      : "Paused by Peer"
                    : selectedPeer.state === "paused"
                    ? zh
                      ? "已暂停"
                      : "Paused"
                    : selectedPeer.state === "connecting"
                    ? t.devices.statusConnecting
                    : selectedPeer.remote
                    ? selectedPeer.remote.transport.toLowerCase().includes("awdl")
                      ? zh
                        ? "AWDL 直连"
                        : "AWDL P2P"
                      : zh
                      ? "局域网"
                      : "LAN"
                    : zh
                    ? "离线"
                    : "Offline"}
                </div>
              </div>
              <div>
                <div className="text-[var(--text-tertiary)]">{zh ? "往返延迟" : "Latency"}</div>
                <div className="font-mono text-[var(--text-primary)] mt-0.5">
                  {selectedPeer.remote?.last_heartbeat_rtt_us != null
                    ? selectedPeer.remote.last_heartbeat_rtt_us < 1000
                      ? "<1 ms"
                      : `${(selectedPeer.remote.last_heartbeat_rtt_us / 1000).toFixed(1)} ms`
                    : "—"}
                </div>
              </div>
              <div>
                <div className="text-[var(--text-tertiary)]">{zh ? "连接地址" : "Address"}</div>
                <div
                  className="font-mono text-[var(--text-primary)] mt-0.5 truncate"
                  title={selectedPeer.remote?.remote_addr ?? selectedPeer.known?.last_addr ?? ""}
                >
                  {selectedPeer.remote?.transport.toLowerCase().includes("awdl")
                    ? zh
                      ? "点对点直连"
                      : "Direct P2P"
                    : selectedPeer.remote?.remote_addr ?? selectedPeer.known?.last_addr ?? "—"}
                </div>
              </div>
            </div>
          )}
        </SettingsGroup>
      </div>

      {/* 3. Unified Single Configuration Card for Selected Device (Control + Files + Input Overrides) */}
      {selectedPeer && (
        <SettingsGroup
          title={
            renamingTarget === selectedPeer.host_id
              ? undefined
              : `${selectedPeer.host_name} · ${zh ? "设备配置" : "Device Configuration"}`
          }
          action={
            <div className="flex flex-wrap items-center gap-2">
              {renamingTarget === selectedPeer.host_id ? (
                <div className="flex items-center gap-1.5">
                  <input
                    type="text"
                    value={renameDraft}
                    autoFocus
                    onChange={(e) => setRenameDraft(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") commitRename();
                      if (e.key === "Escape") setRenamingTarget(null);
                    }}
                    placeholder={zh ? "留空恢复原主机名" : "Empty = original hostname"}
                    className="w-44 rounded-md border border-[var(--accent)] bg-[var(--bg-card)] px-2 py-1 text-[12px] text-[var(--text-primary)] focus:outline-none"
                  />
                  <button
                    type="button"
                    onClick={commitRename}
                    className="rounded-md bg-[var(--accent)] text-white px-2.5 py-1 text-[11.5px] font-medium cursor-pointer"
                  >
                    {zh ? "保存" : "Save"}
                  </button>
                  <button
                    type="button"
                    onClick={() => setRenamingTarget(null)}
                    className="rounded-md bg-[var(--bg-input)] text-[var(--text-secondary)] px-2 py-1 text-[11.5px] cursor-pointer"
                  >
                    {t.devices.cancel}
                  </button>
                </div>
              ) : (
                <button
                  type="button"
                  onClick={() => startRename(selectedPeer.host_id, selectedPeer.host_name)}
                  className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-secondary)] hover:text-[var(--text-primary)] px-2.5 py-1 text-[11.5px] font-medium transition cursor-pointer"
                >
                  <Edit3 className="w-3 h-3" />
                  {zh ? "重命名" : "Rename"}
                </button>
              )}
              {(selectedPeer.state === "active" || selectedPeer.state === "connected") && (
                <>
                  <button
                    type="button"
                    disabled={snapshot.paused || sendingFileTo === selectedPeer.host_id}
                    onClick={() => {
                      setSendingFileTo(selectedPeer.host_id);
                      Promise.resolve(onPickAndSendFile(selectedPeer.host_id)).finally(() =>
                        setSendingFileTo((cur) => (cur === selectedPeer.host_id ? null : cur))
                      );
                    }}
                    className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-primary)] px-2.5 py-1 text-[11.5px] font-medium transition cursor-pointer disabled:opacity-40"
                  >
                    <FileUp className="w-3.5 h-3.5 text-[var(--text-secondary)]" />
                    {sendingFileTo === selectedPeer.host_id
                      ? zh
                        ? "选择中…"
                        : "Choosing…"
                      : t.devices.sendFileBtn}
                  </button>
                  <button
                    type="button"
                    disabled={
                      snapshot.paused ||
                      grabbingFrom === selectedPeer.host_id ||
                      selectedPeer.remote?.supports_context_pull === false
                    }
                    title={
                      selectedPeer.remote?.supports_context_pull === false
                        ? zh
                          ? `对方正在兼容模式（协议 v${selectedPeer.remote.protocol_version ?? 5}），升级后可用抓窗口`
                          : `Peer is in compatibility mode (protocol v${selectedPeer.remote.protocol_version ?? 5}); update it to use Window Grab`
                        : undefined
                    }
                    onClick={() => {
                      setGrabbingFrom(selectedPeer.host_id);
                      Promise.resolve(
                        onPullRemoteContext(selectedPeer.host_id, "active-window")
                      ).finally(() =>
                        setGrabbingFrom((cur) => (cur === selectedPeer.host_id ? null : cur))
                      );
                    }}
                    className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-primary)] px-2.5 py-1 text-[11.5px] font-medium transition cursor-pointer disabled:opacity-40"
                  >
                    <Camera className="w-3.5 h-3.5 text-[var(--text-secondary)]" />
                    {grabbingFrom === selectedPeer.host_id
                      ? zh
                        ? "抓取中…"
                        : "Grabbing…"
                      : zh
                      ? "抓窗口"
                      : "Grab Window"}
                  </button>
                  <button
                    type="button"
                    disabled={
                      snapshot.paused ||
                      grabbingFrom === selectedPeer.host_id ||
                      selectedPeer.remote?.supports_context_pull === false
                    }
                    title={
                      selectedPeer.remote?.supports_context_pull === false
                        ? zh
                          ? `对方正在兼容模式（协议 v${selectedPeer.remote.protocol_version ?? 5}），升级后可用抓整屏`
                          : `Peer is in compatibility mode (protocol v${selectedPeer.remote.protocol_version ?? 5}); update it to use Screen Grab`
                        : zh
                        ? "抓取对方主屏幕整屏画面并写入剪贴板"
                        : "Grab the remote peer's full screen to clipboard"
                    }
                    onClick={() => {
                      setGrabbingFrom(selectedPeer.host_id);
                      Promise.resolve(
                        onPullRemoteContext(selectedPeer.host_id, "display")
                      ).finally(() =>
                        setGrabbingFrom((cur) => (cur === selectedPeer.host_id ? null : cur))
                      );
                    }}
                    className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-primary)] px-2.5 py-1 text-[11.5px] font-medium transition cursor-pointer disabled:opacity-40"
                  >
                    <Monitor className="w-3.5 h-3.5 text-[var(--text-secondary)]" />
                    {zh ? "抓整屏" : "Grab Screen"}
                  </button>
                  <button
                    type="button"
                    disabled={snapshot.paused || selectedPeer.direction === "incoming-only"}
                    onClick={() => onSwitchHost(selectedPeer.host_id)}
                    className="rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] disabled:opacity-40 text-white px-2.5 py-1 text-[11.5px] font-medium transition cursor-pointer"
                  >
                    {t.status.focusBtn}
                  </button>
                </>
              )}
              {selectedPeer.state === "offline" && selectedPeer.known?.last_addr && (
                <button
                  type="button"
                  onClick={() => {
                    setDismissedDialKey(null);
                    onConnectPeer(selectedPeer.known?.last_addr ?? "");
                  }}
                  className="rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white px-2.5 py-1 text-[11.5px] font-medium cursor-pointer"
                >
                  {t.devices.connectKnownBtn}
                </button>
              )}
              {selectedPeer.state === "paused" ? (
                <button
                  type="button"
                  onClick={() => onSetPeerDisabled(selectedPeer.host_id, false)}
                  className="inline-flex items-center gap-1 rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white px-2.5 py-1 text-[11.5px] font-medium transition cursor-pointer"
                >
                  <Play className="w-3 h-3" />
                  {zh ? "恢复连接" : "Resume Device"}
                </button>
              ) : (
                <button
                  type="button"
                  onClick={() => onSetPeerDisabled(selectedPeer.host_id, true)}
                  className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:border-[var(--amber)]/50 hover:text-[var(--amber)] text-[var(--text-secondary)] px-2.5 py-1 text-[11.5px] font-medium transition cursor-pointer"
                >
                  <Pause className="w-3 h-3" />
                  {zh ? "暂停设备" : "Pause Device"}
                </button>
              )}
              {confirmRevokeId === selectedPeer.host_id ? (
                <div className="inline-flex items-center gap-1">
                  <button
                    type="button"
                    onClick={() => {
                      setConfirmRevokeId(null);
                      onRevokePeer(selectedPeer.host_id);
                    }}
                    className="rounded-md bg-[var(--red)] text-white px-2.5 py-1 text-[11.5px] font-medium cursor-pointer"
                  >
                    {zh ? "确认移除" : "Confirm Forget"}
                  </button>
                  <button
                    type="button"
                    onClick={() => setConfirmRevokeId(null)}
                    className="rounded-md bg-[var(--bg-input)] text-[var(--text-secondary)] px-2 py-1 text-[11.5px] cursor-pointer"
                  >
                    {t.devices.cancel}
                  </button>
                </div>
              ) : (
                <button
                  type="button"
                  onClick={() => setConfirmRevokeId(selectedPeer.host_id)}
                  className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:border-[var(--red)]/40 hover:text-[var(--red)] text-[var(--text-secondary)] px-2.5 py-1 text-[11.5px] font-medium transition cursor-pointer"
                >
                  <Trash2 className="w-3.5 h-3.5" />
                  {t.devices.revokeBtn}
                </button>
              )}
            </div>
          }
        >
          <SettingsRow
            icon={<ArrowLeftRight className="w-4 h-4" />}
            title={zh ? "控制方向" : "Control Direction"}
            description={
              zh
                ? "设置本机与该设备之间的鼠标键盘控制流向（剪贴板与传文件独立生效）"
                : "Control flow for keyboard & pointer (clipboard & files stay independent)"
            }
            right={
              <AppleSegmented<PeerDirection>
                size="sm"
                value={selectedPeer.direction}
                onChange={(dir) => onSetPeerDirection(selectedPeer.host_id, dir)}
                options={[
                  { value: "bidirectional", label: t.devices.dirBidirectional },
                  { value: "outgoing-only", label: t.devices.dirOutgoing },
                  { value: "incoming-only", label: t.devices.dirIncoming },
                ]}
              />
            }
          />

          <SettingsRow
            title={zh ? "复制文件时自动发给它" : "Auto-send copied files to this device"}
            description={
              zh
                ? "开启后在本机复制文件时自动加密发送给这台电脑"
                : "Automatically send files copied on this computer to this device"
            }
            right={
              <AppleSwitch
                checked={autoFileOut.has(selectedPeer.host_id)}
                onChange={(v) => onSetFileSharing(selectedPeer.host_id, v)}
              />
            }
          />

          <SettingsRow
            title={zh ? "免确认接收它发来的文件" : "Auto-accept incoming files from this device"}
            right={
              <AppleSwitch
                checked={autoFileIn.has(selectedPeer.host_id)}
                onChange={(v) => onSetIncomingFileSharing(selectedPeer.host_id, v)}
              />
            }
          />

          <SettingsRow
            icon={<Camera className="w-4 h-4" />}
            title={zh ? "允许它按需抓取本机窗口画面" : "Allow on-demand window grab from this device"}
            description={
              <div className="space-y-1">
                <div>
                  {zh
                    ? "默认关闭。开启后，对方可按需抓取本机当前前台窗口单帧截图（锁屏、密码框与隐私忽略应用会自动拦截）。"
                    : "Off by default. Lets this peer pull a single-frame PNG of your active window on demand (blocked on lock screen, Secure Input, and ignored apps)."}
                </div>
                {snapshot.os === "MacOS" &&
                  contextPullAllowed.has(selectedPeer.host_id) &&
                  !snapshot.screen_capture_trusted && (
                    <button
                      type="button"
                      onClick={onOpenScreenCapture}
                      className="inline-flex items-center gap-1 text-[11px] font-medium text-[var(--accent)] hover:underline cursor-pointer"
                    >
                      {zh
                        ? "尚未授予 macOS 录屏权限 · 点击前往授权"
                        : "macOS Screen Recording not granted yet · Authorize"}
                    </button>
                  )}
              </div>
            }
            right={
              <AppleSwitch
                checked={contextPullAllowed.has(selectedPeer.host_id)}
                onChange={(v) => onSetContextPullPermission(selectedPeer.host_id, v)}
              />
            }
          />

          <SettingsRow
            icon={<Keyboard className="w-4 h-4" />}
            title={
              zh ? "此设备的专属输入与布局" : "Per-Device Input & Layout"
            }
            description={
              hasKeyboardOverride(selectedOverride) || hasPointerOverride(selectedOverride)
                ? zh
                  ? `已单独配置：${[
                      hasKeyboardOverride(selectedOverride) ? "键盘" : null,
                      hasPointerOverride(selectedOverride) ? "指针触控" : null,
                    ]
                      .filter(Boolean)
                      .join("、")}`
                  : `Custom overrides: ${[
                      hasKeyboardOverride(selectedOverride) ? "Keyboard" : null,
                      hasPointerOverride(selectedOverride) ? "Pointer" : null,
                    ]
                      .filter(Boolean)
                      .join(", ")}`
                : zh
                ? "当前继承全局默认，可前往对应页面为这台设备单独覆盖"
                : "Inheriting global defaults; customize in Keyboard or Pointer"
            }
            right={
              <div className="flex flex-wrap items-center gap-1.5">
                {selectedPeer.remote && (
                  <button
                    type="button"
                    onClick={onGoToDisplays}
                    className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[11.5px] font-medium text-[var(--text-primary)] px-2.5 py-1 cursor-pointer"
                  >
                    <LayoutGrid className="w-3 h-3 text-[var(--text-secondary)]" />
                    {zh ? "屏幕布局" : "Layout"}
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => onOpenScopedInput("keyboard", selectedPeer.host_id)}
                  className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[11.5px] font-medium text-[var(--text-primary)] px-2.5 py-1 cursor-pointer"
                >
                  <Keyboard className="w-3 h-3 text-[var(--text-secondary)]" />
                  {zh ? "键盘" : "Keyboard"}
                </button>
                <button
                  type="button"
                  onClick={() => onOpenScopedInput("pointer", selectedPeer.host_id)}
                  className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[11.5px] font-medium text-[var(--text-primary)] px-2.5 py-1 cursor-pointer"
                >
                  <MousePointer2 className="w-3 h-3 text-[var(--text-secondary)]" />
                  {zh ? "指针触控" : "Pointer"}
                </button>
              </div>
            }
          />
        </SettingsGroup>
      )}

      {/* 4. Passively Discovered Nearby Unpaired Devices (separate from connection topology) */}
      <SettingsGroup
        title={t.devices.nearbyTitle}
        subtitle={t.devices.nearbyHint}
        action={
          <button
            type="button"
            disabled={refreshingDiscovery}
            onClick={() => {
              setRefreshingDiscovery(true);
              Promise.resolve(onRefreshDiscovery()).finally(() => {
                window.setTimeout(() => setRefreshingDiscovery(false), 600);
              });
            }}
            className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-primary)] px-2.5 py-1 text-[11.5px] font-medium transition cursor-pointer disabled:opacity-50"
          >
            <RefreshCw
              className={`w-3 h-3 text-[var(--text-secondary)] ${
                refreshingDiscovery ? "animate-spin" : ""
              }`}
            />
            {t.devices.nearbyRefreshBtn}
          </button>
        }
      >
        {visibleNearbyDialError && (
          <div
            role="alert"
            className="px-4 py-2 bg-[var(--amber-soft)] border-b border-[var(--amber)]/25 flex items-center justify-between gap-2 text-[11.5px] text-[var(--amber)]"
          >
            <span>
              {visibleNearbyDialError.address} · {dialIssueMessage(visibleNearbyDialError)}
            </span>
            <button
              type="button"
              onClick={() => setDismissedErrorKey(dialErrorKey)}
              className="p-0.5 rounded hover:bg-[var(--amber)]/15 text-[var(--amber)] cursor-pointer shrink-0"
              title={zh ? "关闭提示" : "Dismiss"}
            >
              <X className="w-3.5 h-3.5" />
            </button>
          </div>
        )}
        {nearbyDevices.length === 0 ? (
          <div className="px-4 py-3 text-[12px] text-[var(--text-tertiary)]">
            {t.devices.nearbyEmpty}
          </div>
        ) : (
          nearbyDevices.map((dev) => {
            const canConnect =
              dev.state !== "incompatible" &&
              Boolean(dev.known?.last_addr || dev.known?.awdl_available);
            const transportHint =
              dev.known?.awdl_available && dev.known?.last_addr
                ? `${t.devices.linkLan} / ${t.devices.linkAwdl}`
                : dev.known?.awdl_available
                ? t.devices.linkAwdl
                : t.devices.linkLan;
            return (
              <div
                key={dev.host_id}
                className="px-4 py-2.5 flex items-center justify-between gap-3"
              >
                <div className="flex items-center gap-2.5 min-w-0">
                  <div className="w-8 h-8 rounded-lg bg-[var(--bg-input)] border border-[var(--border-hairline)] flex items-center justify-center text-[var(--text-primary)] shrink-0">
                    {dev.state === "incompatible" ? (
                      <AlertTriangle className="w-4 h-4 text-[var(--red)]" />
                    ) : dev.os === "MacOS" ? (
                      <Laptop className="w-4 h-4" />
                    ) : (
                      <Monitor className="w-4 h-4" />
                    )}
                  </div>
                  <div className="min-w-0">
                    <div className="flex items-center gap-2 flex-wrap">
                      <span className="text-[13px] font-semibold text-[var(--text-primary)] truncate">
                        {dev.host_name}
                      </span>
                      {stateBadge(dev)}
                    </div>
                    <div className="flex items-center gap-1.5 text-[11px] text-[var(--text-secondary)] mt-0.5">
                      <span>{dev.os === "MacOS" ? "macOS" : dev.os}</span>
                      <span>·</span>
                      <span className="font-mono">{transportHint}</span>
                      {dev.state === "incompatible" && (
                        <>
                          <span>·</span>
                          <span className="text-[var(--red)]">
                            {zh
                              ? `对方协议 v${dev.known?.protocol_version ?? "?"}，本机 v${
                                  snapshot.protocol_version ?? "?"
                                }`
                              : `Remote v${dev.known?.protocol_version ?? "?"}, local v${
                                  snapshot.protocol_version ?? "?"
                                }`}
                          </span>
                        </>
                      )}
                    </div>
                  </div>
                </div>
                <div className="flex items-center gap-1.5 shrink-0">
                  {dev.state === "connecting" ? (
                    <button
                      type="button"
                      disabled
                      className="inline-flex items-center gap-1.5 rounded-md bg-[var(--accent)]/70 text-white text-[11.5px] font-medium px-3 py-1 cursor-wait"
                    >
                      <RefreshCw className="w-3 h-3 animate-spin" />
                      {zh ? "连接中…" : "Connecting…"}
                    </button>
                  ) : (
                    canConnect && (
                      <button
                        type="button"
                        onClick={() => {
                          setRemoteCodeRetryError(false);
                          setDismissedDialKey(null);
                          void onConnectPeer("", null, dev.host_id, dev.host_name);
                        }}
                        className="rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[11.5px] font-medium px-3 py-1 cursor-pointer transition"
                      >
                        {t.devices.connectKnownBtn}
                      </button>
                    )
                  )}
                </div>
              </div>
            );
          })
        )}
      </SettingsGroup>

      {/* 5. Pending & Recent File Transfers */}
      {pendingIncoming.length > 0 && (
        <SettingsGroup title={t.devices.pendingIncomingTitle}>
          {pendingIncoming.map((xf) => (
            <SettingsRow
              key={`pending-${xf.peer_host_id}-${xf.transfer_id}`}
              title={xf.file_name}
              description={`${peerNameMap[xf.peer_host_id] ?? xf.peer_host_id} · ${formatBytes(xf.total_bytes)}`}
              right={
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    onClick={() => onRejectIncomingFile(xf.peer_host_id, xf.transfer_id)}
                    className="rounded-md border border-[var(--border-hairline)] px-2.5 py-1 text-[11.5px] font-medium cursor-pointer"
                  >
                    {t.devices.rejectFileBtn}
                  </button>
                  <button
                    type="button"
                    onClick={() => onAcceptIncomingFile(xf.peer_host_id, xf.transfer_id)}
                    className="rounded-md bg-[var(--accent)] text-white px-2.5 py-1 text-[11.5px] font-medium cursor-pointer"
                  >
                    {t.devices.acceptFileBtn}
                  </button>
                </div>
              }
            />
          ))}
        </SettingsGroup>
      )}

      {recentTransfers.length > 0 && (
        <SettingsGroup title={t.devices.recentTransfersTitle}>
          {recentTransfers.slice(0, 5).map((xf) => {
            const badge = renderTransferStatus(xf);
            return (
              <SettingsRow
                key={`${xf.peer_host_id}-${xf.direction}-${xf.transfer_id}`}
                title={
                  <div className="flex items-center gap-2">
                    <span className="truncate max-w-[300px]">{xf.file_name}</span>
                    <span className="font-mono text-[11px] text-[var(--text-tertiary)]">
                      {formatBytes(xf.total_bytes)}
                    </span>
                  </div>
                }
                description={xf.saved_path ?? peerNameMap[xf.peer_host_id] ?? xf.peer_host_id}
                right={
                  <div className="flex items-center gap-1.5">
                    {xf.status === "completed" && xf.saved_path && (
                      <button
                        type="button"
                        onClick={() => void revealInFolder(xf.saved_path!)}
                        className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-primary)] px-2 py-0.5 text-[11px] font-medium cursor-pointer transition"
                      >
                        <FolderOpen className="w-3 h-3 text-[var(--text-secondary)]" />
                        {zh ? "打开目录" : "Show"}
                      </button>
                    )}
                    <span
                      className={`text-[11px] font-medium px-2 py-0.5 rounded-full ${badge.tone}`}
                    >
                      {badge.label}
                    </span>
                  </div>
                }
              />
            );
          })}
        </SettingsGroup>
      )}

      {/* Sleek macOS-style Pair-Code Sheet */}
      {activePairPrompt && (
        <div
          className="fixed inset-0 z-50 bg-black/35 backdrop-blur-[3px] flex items-center justify-center p-4"
          onClick={() => {
            setRemoteCodeTarget(null);
            setRemoteCodeRetryError(false);
            setRemoteCodeInput("");
            setDismissedDialKey(activePairPrompt.hostId ?? activePairPrompt.addr);
          }}
        >
          <div
            className="w-full max-w-[336px] rounded-2xl border border-[var(--border-hairline)] bg-[var(--bg-card)] p-5 space-y-4"
            style={{ boxShadow: "0 20px 50px rgba(0, 0, 0, 0.28)" }}
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-2.5 min-w-0">
                <div className="w-8 h-8 rounded-xl bg-[var(--accent-soft)] text-[var(--accent)] flex items-center justify-center shrink-0">
                  <Laptop className="w-4 h-4" />
                </div>
                <div className="min-w-0">
                  <h3 className="text-[14px] font-semibold text-[var(--text-primary)] truncate">
                    {zh ? `连接 ${activePairPrompt.label}` : `Connect to ${activePairPrompt.label}`}
                  </h3>
                  <p className="text-[11.5px] text-[var(--text-secondary)]">
                    {zh ? "输入对方屏幕上的 6 位配对码" : "Enter the 6-character code on that screen"}
                  </p>
                </div>
              </div>
              <button
                type="button"
                onClick={() => {
                  setRemoteCodeTarget(null);
                  setRemoteCodeRetryError(false);
                  setRemoteCodeInput("");
                  setDismissedDialKey(activePairPrompt.hostId ?? activePairPrompt.addr);
                }}
                className="p-1 rounded-lg text-[var(--text-tertiary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-input)] transition cursor-pointer"
              >
                <X className="w-4 h-4" />
              </button>
            </div>

            <form onSubmit={handleSubmitRemotePairCode} className="space-y-3">
              <input
                type="text"
                autoCapitalize="none"
                autoCorrect="off"
                spellCheck={false}
                autoFocus
                maxLength={12}
                value={remoteCodeInput}
                onChange={(e) => setRemoteCodeInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Escape") {
                    setRemoteCodeTarget(null);
                    setRemoteCodeRetryError(false);
                    setRemoteCodeInput("");
                    setDismissedDialKey(activePairPrompt.hostId ?? activePairPrompt.addr);
                  }
                }}
                placeholder="123 456"
                className="w-full rounded-xl bg-[var(--bg-input)] border border-[var(--border-hairline)] focus:border-[var(--accent)] focus:ring-2 focus:ring-[var(--accent)]/20 px-3 py-2.5 font-mono text-[20px] font-semibold tracking-[0.22em] text-center text-[var(--text-primary)] placeholder:text-[var(--text-tertiary)]/50 focus:outline-none transition"
              />
              {remoteCodeRetryError && (
                <p className="text-[11.5px] text-[var(--red)] text-center">
                  {zh ? "配对码不匹配，请核对对方屏幕后重试" : "Code didn't match — check the other screen and retry"}
                </p>
              )}
              <div className="flex items-center gap-2 pt-0.5">
                <button
                  type="button"
                  onClick={() => {
                    setRemoteCodeTarget(null);
                    setRemoteCodeRetryError(false);
                    setRemoteCodeInput("");
                    setDismissedDialKey(activePairPrompt.hostId ?? activePairPrompt.addr);
                  }}
                  className="flex-1 rounded-xl bg-[var(--bg-input)] hover:bg-[var(--border-hairline)] text-[var(--text-secondary)] text-[12.5px] font-medium py-2 transition cursor-pointer"
                >
                  {t.devices.cancel}
                </button>
                <button
                  type="submit"
                  disabled={!normalizePairCode(remoteCodeInput)}
                  className="flex-1 rounded-xl bg-[var(--accent)] hover:bg-[var(--accent-hover)] disabled:opacity-40 text-white text-[12.5px] font-medium py-2 transition cursor-pointer"
                >
                  {t.devices.connectBtn}
                </button>
              </div>
            </form>
          </div>
        </div>
      )}
    </div>
  );
};
