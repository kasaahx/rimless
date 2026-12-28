import React, { useMemo, useState } from "react";
import {
  AlertTriangle,
  ArrowLeft,
  ArrowLeftRight,
  ArrowRight,
  Check,
  Copy,
  Edit3,
  FileUp,
  Globe,
  Keyboard,
  Laptop,
  Monitor,
  Plus,
  Radio,
  RotateCcw,
  ShieldAlert,
  Sliders,
  Trash2,
  Wifi,
  X,
} from "lucide-react";
import { DEFAULT_GESTURE_RULES, DEFAULT_KEY_RULES, DEFAULT_SCROLL_PROFILE } from "../api";
import { COPY, type Locale } from "../i18n";
import type {
  DaemonStatusSnapshot,
  FileTransferSummary,
  GestureMode,
  GestureRuleConfig,
  KeyRuleConfig,
  KnownPeerSummary,
  OsKind,
  PeerDirection,
  PeerInputOverride,
  PendingPeerSummary,
  RemotePeerSummary,
  ScrollProfile,
} from "../types";
import {
  AppleSegmented,
  AppleSwitch,
  PageHeader,
  SettingsGroup,
  SettingsRow,
} from "./AppleControls";
import { GestureRulesEditor } from "./GestureRulesEditor";
import { KeymapPanel } from "./KeymapPanel";

interface DevicesViewProps {
  locale: Locale;
  snapshot: DaemonStatusSnapshot;
  highlightId: string | null;
  onSwitchHost: (targetHostId: string) => void;
  onSavePairCode: (code: string) => void;
  onToggleAwdl: (enabled: boolean) => void;
  onConnectPeer: (addr: string) => void;
  onApprovePeer: (hostId: string) => void;
  onRejectPeer: (hostId: string) => void;
  onRevokePeer: (hostId: string) => void;
  onPickAndSendFile: (targetHostId: string) => void;
  onAcceptIncomingFile: (peerHostId: string, transferId: number) => void;
  onRejectIncomingFile: (peerHostId: string, transferId: number) => void;
  onSetFileSharing: (hostId: string | null, enabled: boolean) => void;
  onSetIncomingFileSharing: (hostId: string, enabled: boolean) => void;
  onSetPeerDirection: (hostId: string, direction: PeerDirection) => void;
  onSetPeerInputOverride: (hostId: string, override: PeerInputOverride | null) => void;
}

interface UnifiedPeer {
  host_id: string;
  host_name: string;
  os: OsKind;
  online: boolean;
  direction: PeerDirection;
  remote?: RemotePeerSummary;
  known?: KnownPeerSummary;
  hasOverride: boolean;
}

function formatPairCode(code: string): string {
  const digits = code.replace(/\s+/g, "");
  if (digits.length === 6) return `${digits.slice(0, 3)} ${digits.slice(3)}`;
  return code || "------";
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
  onConnectPeer,
  onApprovePeer,
  onRejectPeer,
  onRevokePeer,
  onPickAndSendFile,
  onAcceptIncomingFile,
  onRejectIncomingFile,
  onSetFileSharing,
  onSetIncomingFileSharing,
  onSetPeerDirection,
  onSetPeerInputOverride,
}) => {
  const t = COPY[locale];
  const zh = locale === "zh";
  const pendingPeers: PendingPeerSummary[] = snapshot.pending_peers ?? [];
  const knownPeers: KnownPeerSummary[] = snapshot.known_peers ?? [];
  const recentTransfers: FileTransferSummary[] = snapshot.recent_transfers ?? [];
  const pendingIncoming: FileTransferSummary[] = snapshot.pending_incoming_files ?? [];
  const connectedIds = new Set(snapshot.peers.map((peer) => peer.host_id));
  const dialIssue = snapshot.manual_dial_issue;

  const autoFileOut = useMemo(() => new Set(snapshot.auto_file_peers ?? []), [snapshot.auto_file_peers]);
  const autoFileIn = useMemo(
    () => new Set(snapshot.auto_accept_file_peers ?? []),
    [snapshot.auto_accept_file_peers]
  );

  // Combine online + trusted offline peers for the topology & inspector
  const unifiedPeers = useMemo<UnifiedPeer[]>(() => {
    const list: UnifiedPeer[] = [];
    const seen = new Set<string>();
    const overrides = snapshot.peer_overrides ?? {};
    const directions = snapshot.peer_directions ?? {};

    for (const peer of snapshot.peers) {
      seen.add(peer.host_id);
      list.push({
        host_id: peer.host_id,
        host_name: peer.host_name,
        os: peer.os,
        online: true,
        direction: peer.direction ?? directions[peer.host_id] ?? "bidirectional",
        remote: peer,
        known: knownPeers.find((k) => k.host_id === peer.host_id),
        hasOverride: Boolean(peer.has_input_override || overrides[peer.host_id]),
      });
    }
    for (const k of knownPeers) {
      if (seen.has(k.host_id) || !k.trusted) continue;
      seen.add(k.host_id);
      list.push({
        host_id: k.host_id,
        host_name: k.host_name,
        os: k.os,
        online: false,
        direction: directions[k.host_id] ?? "bidirectional",
        known: k,
        hasOverride: Boolean(overrides[k.host_id]),
      });
    }
    return list;
  }, [snapshot.peers, snapshot.peer_overrides, snapshot.peer_directions, knownPeers]);

  const [selectedHostId, setSelectedHostId] = useState<string | null>(
    () => snapshot.peers[0]?.host_id ?? null
  );
  const [inspectorTab, setInspectorTab] = useState<"link" | "input">("link");

  const effectiveSelectedId =
    selectedHostId && unifiedPeers.some((p) => p.host_id === selectedHostId)
      ? selectedHostId
      : unifiedPeers[0]?.host_id ?? null;

  const selectedPeer = unifiedPeers.find((p) => p.host_id === effectiveSelectedId) ?? null;

  const nearbyAvailable = knownPeers.filter(
    (p) => !connectedIds.has(p.host_id) && (p.presence === "available" || p.presence === "connecting")
  );
  const incompatiblePeers = knownPeers.filter(
    (p) => !connectedIds.has(p.host_id) && p.presence === "incompatible"
  );

  const currentCode = snapshot.pair_code ?? "";
  const [copied, setCopied] = useState(false);
  const [editingCode, setEditingCode] = useState(false);
  const [draftCode, setDraftCode] = useState(currentCode);
  const [manualIp, setManualIp] = useState("");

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

  const handleSaveCode = () => {
    const cleaned = draftCode.trim();
    if (!cleaned) return;
    onSavePairCode(cleaned);
    setEditingCode(false);
  };

  const handleConnectSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = manualIp.trim();
    if (!trimmed) return;
    onConnectPeer(trimmed);
    setManualIp("");
  };

  const directionShort = (dir: PeerDirection) =>
    dir === "outgoing-only"
      ? t.devices.dirShortOut
      : dir === "incoming-only"
      ? t.devices.dirShortIn
      : t.devices.dirShortBi;

  const selectedOverride: PeerInputOverride | null =
    (selectedPeer && snapshot.peer_overrides?.[selectedPeer.host_id]) || null;

  const updateSelectedOverride = (patch: Partial<PeerInputOverride>) => {
    if (!selectedPeer) return;
    const base: PeerInputOverride = selectedOverride ?? {};
    const next: PeerInputOverride = { ...base, ...patch };
    onSetPeerInputOverride(selectedPeer.host_id, next);
  };

  const enableCustomInputForSelected = () => {
    if (!selectedPeer) return;
    onSetPeerInputOverride(selectedPeer.host_id, {
      key_rules: snapshot.key_rules ?? DEFAULT_KEY_RULES,
      mouse_wheel_scroll: snapshot.mouse_wheel_scroll ?? DEFAULT_SCROLL_PROFILE,
      trackpad_scroll: snapshot.trackpad_scroll ?? DEFAULT_SCROLL_PROFILE,
      gesture_mode: snapshot.gesture_mode,
      gesture_rules: snapshot.gesture_rules ?? DEFAULT_GESTURE_RULES,
    });
  };

  const renderTransferStatus = (xf: FileTransferSummary) => {
    const s = xf.status;
    if (s === "completed")
      return { label: t.devices.transferStatusCompleted, tone: "bg-[var(--green-soft)] text-[var(--green)]" };
    if (s === "awaiting_approval")
      return {
        label: xf.direction === "receive" ? t.devices.transferStatusPendingLocal : t.devices.transferStatusAwaiting,
        tone: "bg-[var(--amber-soft)] text-[var(--amber)]",
      };
    if (s === "sending" || s === "in_progress") {
      const pct = xf.total_bytes > 0 ? Math.min(100, Math.round((xf.transferred_bytes / xf.total_bytes) * 100)) : 0;
      return {
        label: `${s === "sending" ? t.devices.transferStatusSending : t.devices.transferStatusReceiving} ${pct}%`,
        tone: "bg-[var(--accent-soft)] text-[var(--accent)]",
      };
    }
    if (s.startsWith("aborted"))
      return { label: t.devices.transferStatusAborted, tone: "bg-[var(--amber-soft)] text-[var(--amber)]" };
    return { label: t.devices.transferStatusFailed, tone: "bg-[var(--red-soft)] text-[var(--red)]" };
  };

  return (
    <div className="max-w-[900px] mx-auto space-y-5 pb-8">
      <PageHeader title={t.devices.title} subtitle={t.devices.subtitle} />

      {/* 1. Pending Pairing Requests */}
      {pendingPeers.length > 0 && (
        <SettingsGroup title={t.devices.pendingTitle}>
          {pendingPeers.map((p) => (
            <SettingsRow
              key={p.host_id}
              icon={
                <ShieldAlert
                  className={`w-4 h-4 ${p.key_changed ? "text-[var(--red)]" : "text-[var(--amber)]"}`}
                />
              }
              title={
                <div className="flex flex-wrap items-center gap-2">
                  <span>{p.host_name}</span>
                  <span className="font-mono text-[11px] px-1.5 py-0.5 rounded bg-[var(--bg-input)] text-[var(--text-primary)]">
                    {t.devices.securityCodeLabel} {formatPairCode(p.sas_code)}
                  </span>
                  {p.key_changed && (
                    <span className="text-[11px] text-[var(--red)]">{t.devices.keyChangedWarn}</span>
                  )}
                </div>
              }
              description={`${p.os === "MacOS" ? "macOS" : p.os} · ${p.remote_addr}`}
              right={
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    onClick={() => onRejectPeer(p.host_id)}
                    className="inline-flex items-center gap-1 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-secondary)] text-[12px] font-medium px-2.5 py-1 transition cursor-pointer"
                  >
                    <X className="w-3.5 h-3.5" />
                    {t.devices.rejectBtn}
                  </button>
                  <button
                    type="button"
                    onClick={() => onApprovePeer(p.host_id)}
                    className="inline-flex items-center gap-1 rounded-lg bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[12px] font-medium px-3 py-1 transition cursor-pointer"
                  >
                    <Check className="w-3.5 h-3.5" />
                    {t.devices.approveBtn}
                  </button>
                </div>
              }
            />
          ))}
        </SettingsGroup>
      )}

      {/* 2. Interactive Device Control Topology (inspired by T3 environment topology) */}
      <div id="setting-connected-devices" className={hl("setting-connected-devices")}>
        <SettingsGroup title={t.devices.topologyTitle} subtitle={t.devices.topologyHint}>
          {unifiedPeers.length === 0 ? (
            <div className="p-7 flex flex-col items-center text-center space-y-2">
              <div className="w-9 h-9 rounded-full bg-[var(--bg-input)] flex items-center justify-center text-[var(--text-secondary)]">
                <Radio className="w-4 h-4 animate-pulse" />
              </div>
              <div className="text-[13.5px] font-medium text-[var(--text-primary)]">
                {t.devices.noDevicesTitle}
              </div>
              <p className="text-[12px] text-[var(--text-secondary)] max-w-[420px]">
                {t.devices.noDevicesDesc}
              </p>
            </div>
          ) : (
            <div className="p-4 bg-[var(--bg-card-subtle)]">
              {/* Visual Hub -> Peer Link Graph */}
              <div className="flex flex-col md:flex-row items-stretch md:items-center gap-4">
                {/* Local Host Hub Node */}
                <div className="md:w-[210px] shrink-0 rounded-xl border border-[var(--border-strong)] bg-[var(--bg-card)] p-3.5 space-y-1.5">
                  <div className="flex items-center justify-between gap-2">
                    <span className="inline-flex items-center gap-1.5 text-[11px] font-medium text-[var(--accent)]">
                      <span className="w-1.5 h-1.5 rounded-full bg-[var(--accent)]" />
                      {zh ? "本机节点" : "Local Host"}
                    </span>
                    <span className="text-[10.5px] font-mono text-[var(--text-tertiary)]">
                      {snapshot.os === "MacOS" ? "macOS" : snapshot.os}
                    </span>
                  </div>
                  <div className="flex items-center gap-2 text-[13.5px] font-semibold text-[var(--text-primary)]">
                    {snapshot.os === "MacOS" ? (
                      <Laptop className="w-4 h-4 text-[var(--text-secondary)] shrink-0" />
                    ) : (
                      <Monitor className="w-4 h-4 text-[var(--text-secondary)] shrink-0" />
                    )}
                    <span className="truncate">{snapshot.host_name}</span>
                  </div>
                  <div className="text-[11px] font-mono text-[var(--text-tertiary)] truncate">
                    {snapshot.host_id}
                  </div>
                </div>

                {/* Peer Links + Peer Nodes */}
                <div className="flex-1 space-y-2.5 min-w-0">
                  {unifiedPeers.map((peer) => {
                    const selected = peer.host_id === effectiveSelectedId;
                    const isActiveFocus = snapshot.active_target_host_id === peer.host_id;
                    const rttMs =
                      peer.remote?.last_heartbeat_rtt_us != null
                        ? peer.remote.last_heartbeat_rtt_us / 1000
                        : null;
                    const linkType = peer.remote
                      ? peer.remote.transport.toLowerCase().includes("awdl")
                        ? t.devices.linkAwdl
                        : t.devices.linkLan
                      : zh
                      ? "离线"
                      : "Offline";

                    return (
                      <div key={peer.host_id} className="flex items-center gap-2">
                        {/* Link Channel Pill with Direction Arrow */}
                        <div className="hidden sm:flex items-center gap-1.5 shrink-0 w-[168px]">
                          <div className="h-[1px] flex-1 bg-[var(--border-strong)]" />
                          <button
                            type="button"
                            onClick={() => setSelectedHostId(peer.host_id)}
                            className={`inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[10.5px] font-mono transition cursor-pointer ${
                              peer.online
                                ? "border-[var(--border-strong)] bg-[var(--bg-card)] text-[var(--text-primary)] hover:border-[var(--accent)]"
                                : "border-[var(--border-hairline)] bg-[var(--bg-input)] text-[var(--text-tertiary)]"
                            }`}
                          >
                            {directionArrow(peer.direction)}
                            <span>{linkType}</span>
                            {rttMs != null && (
                              <span className="text-[var(--text-tertiary)]">
                                {rttMs < 1 ? "<1ms" : `${rttMs.toFixed(1)}ms`}
                              </span>
                            )}
                          </button>
                          <div className="h-[1px] flex-1 bg-[var(--border-strong)]" />
                        </div>

                        {/* Peer Node Card */}
                        <button
                          type="button"
                          onClick={() => setSelectedHostId(peer.host_id)}
                          className={`flex-1 min-w-0 text-left rounded-xl border px-3.5 py-2.5 transition cursor-pointer bg-[var(--bg-card)] flex items-center justify-between gap-3 ${
                            selected
                              ? "border-[var(--accent)] ring-1 ring-[var(--accent)]/25"
                              : "border-[var(--border-hairline)] hover:border-[var(--border-strong)]"
                          }`}
                        >
                          <div className="flex items-center gap-2.5 min-w-0">
                            <div
                              className={`w-8 h-8 rounded-lg flex items-center justify-center shrink-0 ${
                                peer.online
                                  ? "bg-[var(--bg-input)] text-[var(--text-primary)]"
                                  : "bg-[var(--bg-input)]/60 text-[var(--text-tertiary)]"
                              }`}
                            >
                              {peer.os === "MacOS" ? (
                                <Laptop className="w-4 h-4" />
                              ) : (
                                <Monitor className="w-4 h-4" />
                              )}
                            </div>
                            <div className="min-w-0">
                              <div className="flex items-center gap-1.5">
                                <span
                                  className={`w-1.5 h-1.5 rounded-full shrink-0 ${
                                    peer.online ? "bg-[var(--green)]" : "bg-[var(--text-tertiary)]"
                                  }`}
                                />
                                <span className="text-[13px] font-semibold text-[var(--text-primary)] truncate">
                                  {peer.host_name}
                                </span>
                                {isActiveFocus && (
                                  <span className="text-[10px] font-medium px-1.5 py-0.2 rounded bg-[var(--accent-soft)] text-[var(--accent)]">
                                    {t.status.activeNow}
                                  </span>
                                )}
                                {peer.hasOverride && (
                                  <span className="text-[10px] font-medium px-1.5 py-0.2 rounded bg-[var(--bg-input)] text-[var(--text-secondary)]">
                                    {zh ? "独立键位" : "Custom Input"}
                                  </span>
                                )}
                              </div>
                              <div className="flex items-center gap-2 text-[11px] text-[var(--text-secondary)] mt-0.5">
                                <span>{peer.os === "MacOS" ? "macOS" : peer.os}</span>
                                <span>·</span>
                                <span>{directionShort(peer.direction)}</span>
                                {peer.remote?.remote_addr && (
                                  <>
                                    <span>·</span>
                                    <span className="font-mono truncate">{peer.remote.remote_addr}</span>
                                  </>
                                )}
                              </div>
                            </div>
                          </div>

                          <div className="text-[11px] text-[var(--text-tertiary)] shrink-0">
                            {selected ? (zh ? "已选中" : "Selected") : zh ? "配置 →" : "Inspect →"}
                          </div>
                        </button>
                      </div>
                    );
                  })}
                </div>
              </div>
            </div>
          )}

          {/* 3. Selected Peer Configuration Inspector */}
          {selectedPeer && (
            <div className="bg-[var(--bg-card)]">
              <div className="px-4 py-3 flex flex-wrap items-center justify-between gap-2 bg-[var(--bg-card-subtle)] border-b border-[var(--border-hairline)]">
                <div className="flex items-center gap-2.5">
                  <span className="text-[13px] font-semibold text-[var(--text-primary)]">
                    {selectedPeer.host_name}
                  </span>
                  <span className="font-mono text-[11px] text-[var(--text-tertiary)]">
                    {selectedPeer.host_id}
                  </span>
                </div>

                <div className="flex flex-wrap items-center gap-2">
                  <AppleSegmented<"link" | "input">
                    size="sm"
                    value={inspectorTab}
                    onChange={setInspectorTab}
                    options={[
                      { value: "link", label: zh ? "控制与权限" : "Control & Link" },
                      {
                        value: "input",
                        label: selectedOverride
                          ? zh
                            ? "专属键位与手势 ●"
                            : "Input Override ●"
                          : zh
                          ? "专属键位与手势"
                          : "Input Override",
                      },
                    ]}
                  />

                  {selectedPeer.online && (
                    <>
                      <button
                        type="button"
                        disabled={snapshot.paused}
                        onClick={() => onPickAndSendFile(selectedPeer.host_id)}
                        className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-primary)] px-2.5 py-1 text-[11.5px] font-medium transition cursor-pointer disabled:opacity-40"
                      >
                        <FileUp className="w-3.5 h-3.5 text-[var(--text-secondary)]" />
                        {t.devices.sendFileBtn}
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
                </div>
              </div>

              {inspectorTab === "link" && (
                <div className="divide-y divide-[var(--border-hairline)]">
                  <SettingsRow
                    icon={<ArrowLeftRight className="w-4 h-4" />}
                    title={zh ? "控制方向" : "Control Direction"}
                    description={
                      zh
                        ? "设置本机与该设备之间的鼠标键盘控制流向（剪贴板与传文件独立生效）"
                        : "Choose who can control whom across this link (clipboard & files remain independent)"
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
                      snapshot.auto_send_files
                        ? undefined
                        : zh
                        ? "需同时在「跨屏与同步」开启自动发送总开关"
                        : "Also enable the master switch under Crossing & Sync"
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

                  {selectedPeer.remote && (
                    <div className="px-4 py-2.5 grid grid-cols-2 sm:grid-cols-4 gap-3 text-[11.5px] bg-[var(--bg-card-subtle)]">
                      <div>
                        <div className="text-[var(--text-tertiary)]">{zh ? "通信方式" : "Transport"}</div>
                        <div className="font-mono text-[var(--text-primary)] mt-0.5 flex items-center gap-1">
                          <Wifi className="w-3 h-3 text-[var(--text-secondary)]" />
                          {selectedPeer.remote.transport.toUpperCase()}
                          {selectedPeer.remote.interface_name
                            ? ` (${selectedPeer.remote.interface_name})`
                            : ""}
                        </div>
                      </div>
                      <div>
                        <div className="text-[var(--text-tertiary)]">{zh ? "安全核对码" : "SAS Code"}</div>
                        <div className="font-mono text-[var(--text-primary)] mt-0.5">
                          {formatPairCode(selectedPeer.remote.sas_code)}
                        </div>
                      </div>
                      <div>
                        <div className="text-[var(--text-tertiary)]">{zh ? "实时延迟" : "RTT"}</div>
                        <div className="font-mono text-[var(--text-primary)] mt-0.5">
                          {selectedPeer.remote.last_heartbeat_rtt_us != null
                            ? `${(selectedPeer.remote.last_heartbeat_rtt_us / 1000).toFixed(1)} ms`
                            : "—"}
                        </div>
                      </div>
                      <div>
                        <div className="text-[var(--text-tertiary)]">UDP Tx / Rx</div>
                        <div className="font-mono text-[var(--text-primary)] mt-0.5">
                          {selectedPeer.remote.udp_datagrams_sent} /{" "}
                          {selectedPeer.remote.udp_datagrams_received}
                        </div>
                      </div>
                    </div>
                  )}

                  <div className="px-4 py-2.5 flex items-center justify-between">
                    <span className="text-[11.5px] text-[var(--text-tertiary)]">
                      {selectedPeer.known?.last_addr
                        ? `${zh ? "最近地址" : "Last address"}: ${selectedPeer.known.last_addr}`
                        : selectedPeer.online
                        ? zh
                          ? "当前已建立加密通道"
                          : "Encrypted Noise session active"
                        : zh
                        ? "设备当前离线"
                        : "Device is offline"}
                    </span>
                    <div className="flex items-center gap-2">
                      {!selectedPeer.online && selectedPeer.known?.last_addr && (
                        <button
                          type="button"
                          onClick={() => onConnectPeer(selectedPeer.known?.last_addr ?? "")}
                          className="rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white px-2.5 py-1 text-[11.5px] font-medium cursor-pointer"
                        >
                          {t.devices.connectKnownBtn}
                        </button>
                      )}
                      <button
                        type="button"
                        onClick={() => onRevokePeer(selectedPeer.host_id)}
                        className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] hover:border-[var(--red)]/40 hover:text-[var(--red)] text-[var(--text-secondary)] px-2.5 py-1 text-[11.5px] font-medium transition cursor-pointer"
                      >
                        <Trash2 className="w-3.5 h-3.5" />
                        {t.devices.revokeBtn}
                      </button>
                    </div>
                  </div>
                </div>
              )}

              {inspectorTab === "input" && (
                <div className="p-4 space-y-4">
                  <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card-subtle)] px-3.5 py-2.5">
                    <div className="flex items-center gap-2.5">
                      <Keyboard className="w-4 h-4 text-[var(--accent)]" />
                      <div>
                        <div className="text-[12.5px] font-semibold text-[var(--text-primary)]">
                          {selectedOverride
                            ? zh
                              ? `已为「${selectedPeer.host_name}」启用专属配置`
                              : `Custom input profile active for ${selectedPeer.host_name}`
                            : zh
                            ? "当前跟随全局默认配置"
                            : "Inheriting global input defaults"}
                        </div>
                        <div className="text-[11.5px] text-[var(--text-secondary)]">
                          {zh
                            ? "开启后仅对本机与这台设备生效，不影响其他已连接电脑"
                            : "Overrides apply only between this computer and the selected peer"}
                        </div>
                      </div>
                    </div>

                    {selectedOverride ? (
                      <button
                        type="button"
                        onClick={() => onSetPeerInputOverride(selectedPeer.host_id, null)}
                        className="inline-flex items-center gap-1 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[11.5px] font-medium text-[var(--text-primary)] px-2.5 py-1.5 cursor-pointer"
                      >
                        <RotateCcw className="w-3 h-3" />
                        {zh ? "恢复跟随全局" : "Reset to Global"}
                      </button>
                    ) : (
                      <button
                        type="button"
                        onClick={enableCustomInputForSelected}
                        className="rounded-lg bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[11.5px] font-medium px-3 py-1.5 cursor-pointer"
                      >
                        {zh ? "为此设备自定义" : "Customize for Device"}
                      </button>
                    )}
                  </div>

                  {selectedOverride && (
                    <div className="space-y-4">
                      {/* Per-peer Scroll Override */}
                      <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] divide-y divide-[var(--border-hairline)]">
                        <div className="px-3.5 py-2 text-[12px] font-semibold text-[var(--text-secondary)] flex items-center gap-1.5">
                          <Sliders className="w-3.5 h-3.5" />
                          {zh ? "滚轮与触控板滚动" : "Scroll Profiles"}
                        </div>
                        {(
                          [
                            {
                              field: "mouse_wheel_scroll" as const,
                              label: zh ? "外接鼠标滚轮" : "Mouse Wheel",
                              profile:
                                selectedOverride.mouse_wheel_scroll ??
                                snapshot.mouse_wheel_scroll ??
                                DEFAULT_SCROLL_PROFILE,
                            },
                            {
                              field: "trackpad_scroll" as const,
                              label: zh ? "触控板滚动" : "Trackpad Scroll",
                              profile:
                                selectedOverride.trackpad_scroll ??
                                snapshot.trackpad_scroll ??
                                DEFAULT_SCROLL_PROFILE,
                            },
                          ] as const
                        ).map(({ field, label, profile }) => (
                          <div key={field} className="px-3.5 py-2.5 flex flex-wrap items-center gap-4 text-[12px]">
                            <span className="w-28 font-medium text-[var(--text-primary)]">{label}</span>
                            <label className="inline-flex items-center gap-2 text-[var(--text-secondary)]">
                              <span>{zh ? "反转方向" : "Invert"}</span>
                              <AppleSwitch
                                checked={profile.invert_vertical}
                                onChange={(v) =>
                                  updateSelectedOverride({
                                    [field]: { ...profile, invert_vertical: v } as ScrollProfile,
                                  })
                                }
                              />
                            </label>
                            <div className="flex items-center gap-2 flex-1 min-w-[140px]">
                              <input
                                type="range"
                                min={0.5}
                                max={3.0}
                                step={0.1}
                                value={profile.multiplier}
                                onChange={(e) =>
                                  updateSelectedOverride({
                                    [field]: {
                                      ...profile,
                                      multiplier: Number(e.target.value),
                                    } as ScrollProfile,
                                  })
                                }
                                className="apple-slider flex-1"
                              />
                              <span className="font-mono text-[11px] text-[var(--text-secondary)] w-8 text-right">
                                {profile.multiplier.toFixed(1)}×
                              </span>
                            </div>
                          </div>
                        ))}
                      </div>

                      {/* Per-peer Gesture Mode & Discrete Gesture Mapping */}
                      {snapshot.os === "MacOS" && (
                        <div className="rounded-xl border border-[var(--border-hairline)] bg-[var(--bg-card)] overflow-hidden">
                          <div className="px-3.5 py-2.5 flex flex-wrap items-center justify-between gap-2 border-b border-[var(--border-hairline)]">
                            <span className="text-[12px] font-semibold text-[var(--text-primary)]">
                              {zh ? "此设备触控板手势模式" : "Trackpad Gesture Mode"}
                            </span>
                            <AppleSegmented<GestureMode>
                              size="sm"
                              value={selectedOverride.gesture_mode ?? snapshot.gesture_mode}
                              onChange={(mode) => updateSelectedOverride({ gesture_mode: mode })}
                              options={[
                                { value: "off", label: t.keyboard.gestureOff },
                                { value: "multitouch", label: t.keyboard.gestureShortcut },
                                { value: "multitouch-dock", label: t.keyboard.gestureDock },
                              ]}
                            />
                          </div>
                          {(selectedOverride.gesture_mode ?? snapshot.gesture_mode) !== "off" && (
                            <GestureRulesEditor
                              locale={locale}
                              rules={
                                selectedOverride.gesture_rules ??
                                snapshot.gesture_rules ??
                                DEFAULT_GESTURE_RULES
                              }
                              onChange={(next: GestureRuleConfig) =>
                                updateSelectedOverride({ gesture_rules: next })
                              }
                            />
                          )}
                        </div>
                      )}

                      {/* Per-peer Keymap & Chords */}
                      <KeymapPanel
                        locale={locale}
                        keyRules={
                          selectedOverride.key_rules ?? snapshot.key_rules ?? DEFAULT_KEY_RULES
                        }
                        onUpdate={(next: KeyRuleConfig) =>
                          updateSelectedOverride({ key_rules: next })
                        }
                      />
                    </div>
                  )}
                </div>
              )}
            </div>
          )}
        </SettingsGroup>
      </div>

      {/* Nearby / Incompatible quick list */}
      {(nearbyAvailable.length > 0 || incompatiblePeers.length > 0) && (
        <SettingsGroup title={t.devices.availableDevices}>
          {nearbyAvailable.map((peer) => (
            <SettingsRow
              key={peer.host_id}
              title={peer.host_name}
              description={`${peer.os === "MacOS" ? "macOS" : peer.os}${
                peer.presence === "connecting" ? ` · ${t.devices.statusConnecting}` : ""
              }${peer.last_addr ? ` · ${peer.last_addr}` : ""}`}
              right={
                peer.last_addr && peer.presence === "available" ? (
                  <button
                    type="button"
                    onClick={() => onConnectPeer(peer.last_addr ?? "")}
                    className="rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[12px] font-medium px-3 py-1 transition cursor-pointer"
                  >
                    {t.devices.connectKnownBtn}
                  </button>
                ) : null
              }
            />
          ))}
          {incompatiblePeers.map((peer) => (
            <SettingsRow
              key={peer.host_id}
              icon={<AlertTriangle className="w-4 h-4 text-[var(--amber)]" />}
              title={peer.host_name}
              description={
                zh
                  ? `协议不兼容（对方 v${peer.protocol_version ?? "?"}，本机 v${snapshot.protocol_version ?? "?"}）`
                  : `Incompatible protocol (remote v${peer.protocol_version ?? "?"}, local v${snapshot.protocol_version ?? "?"})`
              }
            />
          ))}
        </SettingsGroup>
      )}

      {/* Pending & Recent File Transfers */}
      {pendingIncoming.length > 0 && (
        <SettingsGroup title={t.devices.pendingIncomingTitle}>
          {pendingIncoming.map((xf) => (
            <SettingsRow
              key={`pending-${xf.peer_host_id}-${xf.transfer_id}`}
              title={xf.file_name}
              description={`${xf.peer_host_id} · ${
                xf.total_bytes >= 1024 * 1024
                  ? `${(xf.total_bytes / (1024 * 1024)).toFixed(1)} MB`
                  : `${Math.max(1, Math.round(xf.total_bytes / 1024))} KB`
              }`}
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
                key={`${xf.direction}-${xf.transfer_id}`}
                title={
                  <div className="flex items-center gap-2">
                    <span className="truncate max-w-[300px]">{xf.file_name}</span>
                    <span className="font-mono text-[11px] text-[var(--text-tertiary)]">
                      {xf.total_bytes >= 1024 * 1024
                        ? `${(xf.total_bytes / (1024 * 1024)).toFixed(1)} MB`
                        : `${Math.max(1, Math.round(xf.total_bytes / 1024))} KB`}
                    </span>
                  </div>
                }
                description={xf.saved_path ?? xf.peer_host_id}
                right={
                  <span className={`text-[11px] font-medium px-2 py-0.5 rounded-full ${badge.tone}`}>
                    {badge.label}
                  </span>
                }
              />
            );
          })}
        </SettingsGroup>
      )}

      {/* 4. Pairing Code, AWDL & Manual IP (Compact Bottom Grid) */}
      <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
        <div id="setting-pair-code" className={hl("setting-pair-code")}>
          <SettingsGroup title={t.devices.pairCodeTitle}>
            <div className="p-3.5 space-y-2.5">
              <p className="text-[11.5px] text-[var(--text-secondary)]">
                {t.devices.pairCodeDesc}
              </p>
              {!editingCode ? (
                <div className="flex items-center justify-between gap-2">
                  <div className="rounded-lg bg-[var(--bg-input)] border border-[var(--border-hairline)] px-3 py-1.5 font-mono text-[18px] font-semibold tracking-[0.16em] text-[var(--text-primary)]">
                    {formatPairCode(currentCode) || "—"}
                  </div>
                  <div className="flex items-center gap-1.5">
                    <button
                      type="button"
                      disabled={!currentCode}
                      onClick={handleCopy}
                      className="inline-flex items-center gap-1 rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[11.5px] font-medium px-2.5 py-1.5 transition cursor-pointer"
                    >
                      {copied ? <Check className="w-3.5 h-3.5" /> : <Copy className="w-3.5 h-3.5" />}
                      {copied ? t.devices.copied : t.devices.copy}
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        setDraftCode(currentCode);
                        setEditingCode(true);
                      }}
                      className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-primary)] text-[11.5px] font-medium px-2.5 py-1.5 transition cursor-pointer"
                    >
                      <Edit3 className="w-3 h-3" />
                      {t.devices.edit}
                    </button>
                  </div>
                </div>
              ) : (
                <div className="flex items-center gap-1.5">
                  <input
                    type="text"
                    value={draftCode}
                    onChange={(e) => setDraftCode(e.target.value)}
                    maxLength={16}
                    autoFocus
                    onKeyDown={(e) => {
                      if (e.key === "Enter") handleSaveCode();
                      if (e.key === "Escape") setEditingCode(false);
                    }}
                    className="flex-1 min-w-0 rounded-md bg-[var(--bg-input)] border border-[var(--accent)] px-2.5 py-1.5 font-mono text-[14px] font-semibold tracking-widest text-[var(--text-primary)] focus:outline-none"
                  />
                  <button
                    type="button"
                    onClick={handleSaveCode}
                    className="rounded-md bg-[var(--accent)] text-white text-[11.5px] font-medium px-2.5 py-1.5 cursor-pointer"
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
            {snapshot.os === "MacOS" && (
              <div id="setting-awdl" className={hl("setting-awdl")}>
                <SettingsRow
                  title={t.devices.awdlTitle}
                  description={t.devices.awdlDesc}
                  right={
                    <AppleSwitch
                      checked={Boolean(snapshot.awdl_enabled)}
                      onChange={onToggleAwdl}
                    />
                  }
                />
              </div>
            )}
          </SettingsGroup>
        </div>

        <div id="setting-manual-ip" className={hl("setting-manual-ip")}>
          <SettingsGroup title={t.devices.manualTitle}>
            <div className="p-3.5 space-y-2.5">
              <form onSubmit={handleConnectSubmit} className="flex items-center gap-1.5">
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
                  className="inline-flex items-center gap-1 rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] disabled:opacity-40 text-white text-[12px] font-medium px-3 py-1.5 transition cursor-pointer"
                >
                  <Plus className="w-3.5 h-3.5" />
                  {t.devices.connectBtn}
                </button>
              </form>

              {dialIssue && (
                <p role="alert" className="text-[11.5px] text-[var(--amber)]">
                  {dialIssue.address} ·{" "}
                  {zh ? "连接失败，请核对版本、配对码或网络。" : "Connection failed. Check version & code."}
                </p>
              )}

              {snapshot.manual_peers && snapshot.manual_peers.length > 0 && (
                <div className="flex flex-wrap items-center gap-1.5">
                  <span className="text-[11px] text-[var(--text-tertiary)]">
                    {t.devices.savedManual}:
                  </span>
                  {snapshot.manual_peers.map((addr) => (
                    <span
                      key={addr}
                      className="font-mono text-[11px] px-1.5 py-0.5 rounded bg-[var(--bg-input)] text-[var(--text-primary)]"
                    >
                      {addr}
                    </span>
                  ))}
                </div>
              )}
            </div>
          </SettingsGroup>
        </div>
      </div>
    </div>
  );
};
