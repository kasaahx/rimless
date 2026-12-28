import React, { useState } from "react";
import {
  AlertTriangle,
  Check,
  Copy,
  Edit3,
  FileUp,
  Globe,
  Laptop,
  Monitor,
  Plus,
  Radio,
  ShieldAlert,
  ShieldCheck,
  Trash2,
  Wifi,
  X,
} from "lucide-react";
import { COPY, type Locale } from "../i18n";
import type {
  DaemonStatusSnapshot,
  FileTransferSummary,
  PendingPeerSummary,
  KnownPeerSummary,
  RemotePeerSummary,
} from "../types";
import { AppleSwitch, SettingsGroup, SettingsRow } from "./AppleControls";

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
}

function formatPairCode(code: string): string {
  const digits = code.replace(/\s+/g, "");
  if (digits.length === 6) {
    return `${digits.slice(0, 3)} ${digits.slice(3)}`;
  }
  return code || "------";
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
}) => {
  const t = COPY[locale];
  const pendingPeers: PendingPeerSummary[] = snapshot.pending_peers ?? [];
  const knownPeers: KnownPeerSummary[] = snapshot.known_peers ?? [];
  const recentTransfers: FileTransferSummary[] = snapshot.recent_transfers ?? [];
  const pendingIncoming: FileTransferSummary[] = snapshot.pending_incoming_files ?? [];
  const connectedIds = new Set(snapshot.peers.map((peer) => peer.host_id));
  const dialIssue = snapshot.manual_dial_issue;
  const mismatchHint = (version: number | null | undefined) => {
    const local = snapshot.protocol_version;
    if (version == null || local == null) return locale === "zh"
      ? "连接未完成，请核对两端的 Rimless 版本、配对码和网络。"
      : "Connection failed. Check both Rimless versions, pairing codes and network access.";
    return locale === "zh"
      ? `对方协议 v${version}，本机 v${local}。请更新${version < local ? "对方" : "本机"}的 Rimless 后重试。`
      : `Remote protocol v${version}, local v${local}. Update Rimless on ${version < local ? "the other" : "this"} computer and retry.`;
  };
  const groupedKnown = {
    incompatible: knownPeers.filter((peer) => peer.presence === "incompatible" && !connectedIds.has(peer.host_id)),
    connecting: knownPeers.filter((peer) => peer.presence === "connecting" && !connectedIds.has(peer.host_id)),
    available: knownPeers.filter((peer) => peer.presence === "available" && !connectedIds.has(peer.host_id)),
    offline: knownPeers.filter((peer) => peer.presence === "offline" && !connectedIds.has(peer.host_id)),
  };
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
      window.setTimeout(() => setCopied(false), 1800);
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

  const renderTransferStatus = (xf: FileTransferSummary) => {
    const s = xf.status;
    if (s === "completed") {
      return {
        label: t.devices.transferStatusCompleted,
        tone: "bg-[var(--green-soft)] text-[var(--green)]",
      };
    }
    if (s === "awaiting_approval") {
      return {
        label: xf.direction === "receive" ? t.devices.transferStatusPendingLocal : t.devices.transferStatusAwaiting,
        tone: "bg-[var(--amber-soft)] text-[var(--amber)]",
      };
    }
    if (s === "sending") {
      const pct =
        xf.total_bytes > 0 ? Math.min(100, Math.round((xf.transferred_bytes / xf.total_bytes) * 100)) : 0;
      return {
        label: `${t.devices.transferStatusSending} ${pct}%`,
        tone: "bg-[var(--accent-soft)] text-[var(--accent)]",
      };
    }
    if (s === "in_progress") {
      const pct =
        xf.total_bytes > 0 ? Math.min(100, Math.round((xf.transferred_bytes / xf.total_bytes) * 100)) : 0;
      return {
        label: `${t.devices.transferStatusReceiving} ${pct}%`,
        tone: "bg-[var(--accent-soft)] text-[var(--accent)]",
      };
    }
    if (s.startsWith("aborted")) {
      return {
        label: t.devices.transferStatusAborted,
        tone: "bg-[var(--amber-soft)] text-[var(--amber)]",
      };
    }
    return {
      label: t.devices.transferStatusFailed,
      tone: "bg-[var(--red)]/15 text-[var(--red)]",
    };
  };

  const renderQualityBadge = (peer: RemotePeerSummary) => {
    const ms =
      peer.last_heartbeat_rtt_us != null ? peer.last_heartbeat_rtt_us / 1000 : null;
    if (ms == null) {
      return (
        <span className="text-[11px] font-medium px-2 py-0.5 rounded-full bg-[var(--green-soft)] text-[var(--green)]">
          {t.devices.qualityExcellent}
        </span>
      );
    }
    const label =
      ms < 8
        ? t.devices.qualityExcellent
        : ms < 25
        ? t.devices.qualityGood
        : t.devices.qualityFair;
    const tone =
      ms < 25
        ? "bg-[var(--green-soft)] text-[var(--green)]"
        : "bg-[var(--amber-soft)] text-[var(--amber)]";
    return (
      <span className={`text-[11px] font-medium px-2 py-0.5 rounded-full ${tone}`}>
        {label} · {ms < 1 ? "<1" : ms.toFixed(1)} ms
      </span>
    );
  };

  return (
    <div className="max-w-[760px] mx-auto space-y-6 pb-8">
      <div>
        <h1 className="text-[22px] font-semibold tracking-tight text-[var(--text-primary)]">
          {t.devices.title}
        </h1>
        <p className="text-[13px] text-[var(--text-secondary)] mt-0.5">{t.devices.subtitle}</p>
      </div>

      {/* 1. Hero Pairing Code Card */}
      <div id="setting-pair-code" className={hl("setting-pair-code")}>
        <SettingsGroup>
          <div className="p-5 flex flex-wrap items-center justify-between gap-4">
            <div className="space-y-1">
              <div className="flex items-center gap-2 text-[13.5px] font-semibold text-[var(--text-primary)]">
                <ShieldCheck className="w-4 h-4 text-[var(--accent)]" />
                {t.devices.pairCodeTitle}
              </div>
              <p className="text-[12px] text-[var(--text-secondary)] max-w-[390px] leading-relaxed">
                {t.devices.pairCodeDesc}
              </p>
            </div>

            {!editingCode ? (
              <div className="flex items-center gap-2.5">
                <div className="rounded-xl bg-[var(--bg-input)] border border-[var(--border-hairline)] px-4 py-2 font-mono text-[24px] font-semibold tracking-[0.14em] text-[var(--text-primary)]">
                  {formatPairCode(currentCode) || "—"}
                </div>
                <div className="flex flex-col gap-1.5">
                  <button
                    type="button"
                    disabled={!currentCode}
                    onClick={handleCopy}
                    className="inline-flex items-center justify-center gap-1.5 rounded-lg bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[12px] font-medium px-3 py-1.5 transition cursor-pointer"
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
                    className="inline-flex items-center justify-center gap-1.5 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-primary)] text-[12px] font-medium px-3 py-1 transition cursor-pointer"
                  >
                    <Edit3 className="w-3 h-3 text-[var(--text-secondary)]" />
                    {t.devices.edit}
                  </button>
                </div>
              </div>
            ) : (
              <div className="flex items-center gap-2">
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
                  className="w-36 rounded-lg bg-[var(--bg-input)] border border-[var(--accent)] px-3 py-2 font-mono text-[16px] font-semibold tracking-widest text-[var(--text-primary)] focus:outline-none"
                />
                <button
                  type="button"
                  onClick={handleSaveCode}
                  className="rounded-lg bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[12px] font-medium px-3.5 py-2 transition cursor-pointer"
                >
                  {t.devices.saveApply}
                </button>
                <button
                  type="button"
                  onClick={() => setEditingCode(false)}
                  className="rounded-lg bg-[var(--bg-input)] text-[var(--text-secondary)] hover:text-[var(--text-primary)] text-[12px] font-medium px-3 py-2 transition cursor-pointer"
                >
                  {t.devices.cancel}
                </button>
              </div>
            )}
          </div>
        </SettingsGroup>
      </div>

      {/* 2. Pending Connection Requests */}
      {pendingPeers.length > 0 && (
        <SettingsGroup title={t.devices.pendingTitle} subtitle={t.devices.pendingDesc}>
          {pendingPeers.map((p) => (
            <SettingsRow
              key={p.host_id}
              icon={
                <div
                  className={`w-10 h-10 rounded-xl flex items-center justify-center ${
                    p.key_changed
                      ? "bg-[var(--red)]/15 text-[var(--red)]"
                      : "bg-[var(--amber-soft)] text-[var(--amber)]"
                  }`}
                >
                  {p.key_changed ? (
                    <AlertTriangle className="w-5 h-5" />
                  ) : (
                    <ShieldAlert className="w-5 h-5" />
                  )}
                </div>
              }
              title={
                <div className="flex flex-wrap items-center gap-2">
                  <span>{p.host_name}</span>
                  <span className="font-mono text-[11px] font-semibold px-2 py-0.5 rounded-full bg-[var(--accent-soft)] text-[var(--accent)]">
                    {t.devices.securityCodeLabel} {formatPairCode(p.sas_code)}
                  </span>
                  {p.key_changed && (
                    <span className="text-[11px] font-semibold px-2 py-0.5 rounded-full bg-[var(--red)]/15 text-[var(--red)]">
                      {t.devices.keyChangedWarn}
                    </span>
                  )}
                </div>
              }
              description={
                <div className="flex flex-wrap items-center gap-2 text-[12px]">
                  <span>{p.os === "MacOS" ? "macOS" : p.os}</span>
                  <span>·</span>
                  <span className="font-mono">{p.remote_addr}</span>
                </div>
              }
              right={
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    onClick={() => onRejectPeer(p.host_id)}
                    className="inline-flex items-center gap-1 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-secondary)] hover:text-[var(--text-primary)] text-[12px] font-medium px-3 py-1.5 transition cursor-pointer"
                  >
                    <X className="w-3.5 h-3.5" />
                    {t.devices.rejectBtn}
                  </button>
                  <button
                    type="button"
                    onClick={() => onApprovePeer(p.host_id)}
                    className="inline-flex items-center gap-1 rounded-lg bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[12px] font-medium px-3.5 py-1.5 transition cursor-pointer"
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

      {groupedKnown.incompatible.length > 0 && (
        <SettingsGroup title={locale === "zh" ? "协议不兼容" : "Incompatible protocol"}>
          {groupedKnown.incompatible.map((peer) => (
            <SettingsRow key={peer.host_id} title={peer.host_name}
              description={mismatchHint(peer.protocol_version)} />
          ))}
        </SettingsGroup>
      )}

      {groupedKnown.connecting.length > 0 && (
        <SettingsGroup title={t.devices.connectingDevices}>
          {groupedKnown.connecting.map((peer) => (
            <SettingsRow
              key={peer.host_id}
              title={peer.host_name}
              description={`${peer.os === "MacOS" ? "macOS" : peer.os} · ${t.devices.statusConnecting}`}
            />
          ))}
        </SettingsGroup>
      )}

      {groupedKnown.available.length > 0 && (
        <SettingsGroup title={t.devices.availableDevices}>
          {groupedKnown.available.map((peer) => (
            <SettingsRow
              key={peer.host_id}
              title={peer.host_name}
              description={`${peer.os === "MacOS" ? "macOS" : peer.os}${peer.last_addr ? ` · ${peer.last_addr}` : ""}`}
              right={
                peer.last_addr ? (
                  <button
                    type="button"
                    onClick={() => onConnectPeer(peer.last_addr ?? "")}
                    className="rounded-lg bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[12px] font-medium px-3.5 py-1.5 transition cursor-pointer"
                  >
                    {t.devices.connectKnownBtn}
                  </button>
                ) : null
              }
            />
          ))}
        </SettingsGroup>
      )}

      {groupedKnown.offline.length > 0 && (
        <SettingsGroup title={t.devices.offlineDevices}>
          {groupedKnown.offline.map((peer) => (
            <SettingsRow
              key={peer.host_id}
              title={peer.host_name}
              description={`${peer.os === "MacOS" ? "macOS" : peer.os} · ${t.devices.statusOffline}${peer.last_addr ? ` · ${peer.last_addr}` : ""}`}
              right={
                <div className="flex items-center gap-2">
                  {peer.last_addr && (
                    <button
                      type="button"
                      onClick={() => onConnectPeer(peer.last_addr ?? "")}
                      className="rounded-lg bg-[var(--bg-input)] text-[var(--text-primary)] text-[12px] font-medium px-3 py-1.5 transition cursor-pointer"
                    >
                      {t.devices.connectKnownBtn}
                    </button>
                  )}
                  <button
                    type="button"
                    title={t.devices.revokeBtn}
                    onClick={() => onRevokePeer(peer.host_id)}
                    className="inline-flex items-center gap-1 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:border-[var(--red)]/40 hover:text-[var(--red)] text-[var(--text-tertiary)] px-2.5 py-1.5 text-[12px] font-medium transition cursor-pointer"
                  >
                    <Trash2 className="w-3.5 h-3.5" />
                    {t.devices.revokeBtn}
                  </button>
                </div>
              }
            />
          ))}
        </SettingsGroup>
      )}

      {/* 3. Connected Computers */}
      <div id="setting-connected-devices" className={hl("setting-connected-devices")}>
        <SettingsGroup title={t.devices.connectedDevices}>
          {snapshot.peers.length === 0 && groupedKnown.offline.length === 0 && groupedKnown.available.length === 0 && groupedKnown.incompatible.length === 0 ? (
            <div className="p-6 flex flex-col items-center text-center space-y-3">
              <div className="w-11 h-11 rounded-full bg-[var(--accent-soft)] flex items-center justify-center text-[var(--accent)]">
                <Radio className="w-5 h-5 animate-pulse" />
              </div>
              <div className="text-[14px] font-semibold text-[var(--text-primary)]">
                {t.devices.noDevicesTitle}
              </div>
              <ol className="text-[12px] text-[var(--text-secondary)] space-y-1.5 text-left max-w-[460px] list-decimal list-inside">
                {t.devices.noDevicesSteps.map((step, i) => (
                  <li key={i}>{step}</li>
                ))}
              </ol>
            </div>
          ) : (
            snapshot.peers.map((peer) => {
              const isActive = snapshot.active_target_host_id === peer.host_id;
              const linkLabel = peer.transport.toLowerCase().includes("awdl")
                ? t.devices.linkAwdl
                : t.devices.linkLan;
              return (
                <SettingsRow
                  key={peer.host_id}
                  icon={
                    <div className="w-10 h-10 rounded-xl bg-[var(--accent-soft)] text-[var(--accent)] flex items-center justify-center">
                      {peer.os === "MacOS" ? (
                        <Laptop className="w-5 h-5" />
                      ) : (
                        <Monitor className="w-5 h-5" />
                      )}
                    </div>
                  }
                  title={
                    <div className="flex items-center gap-2">
                      <span>{peer.host_name}</span>
                      {renderQualityBadge(peer)}
                    </div>
                  }
                  description={
                    <div className="flex items-center gap-2 text-[12px]">
                      <span>{peer.os === "MacOS" ? "macOS" : peer.os}</span>
                      <span>·</span>
                      <span className="inline-flex items-center gap-1">
                        <Wifi className="w-3 h-3" />
                        {linkLabel}
                      </span>
                    </div>
                  }
                  right={
                    <div className="flex items-center gap-2">
                      <button
                        type="button"
                        disabled={snapshot.paused}
                        onClick={() => onPickAndSendFile(peer.host_id)}
                        className="inline-flex items-center gap-1 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-primary)] px-2.5 py-1.5 text-[12px] font-medium transition cursor-pointer"
                      >
                        <FileUp className="w-3.5 h-3.5 text-[var(--accent)]" />
                        {t.devices.sendFileBtn}
                      </button>
                      <button
                        type="button"
                        disabled={snapshot.paused}
                        onClick={() => onSwitchHost(peer.host_id)}
                        className={`rounded-lg px-3.5 py-1.5 text-[12px] font-medium transition cursor-pointer ${
                          isActive
                            ? "bg-[var(--accent)] text-white"
                            : "bg-[var(--bg-input)] text-[var(--text-primary)] hover:bg-[var(--accent-soft)] hover:text-[var(--accent)]"
                        }`}
                      >
                        {isActive ? t.status.activeNow : t.status.focusBtn}
                      </button>
                      <button
                        type="button"
                        title={t.devices.revokeBtn}
                        onClick={() => onRevokePeer(peer.host_id)}
                        className="inline-flex items-center gap-1 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:border-[var(--red)]/40 hover:text-[var(--red)] text-[var(--text-tertiary)] px-2.5 py-1.5 text-[12px] font-medium transition cursor-pointer"
                      >
                        <Trash2 className="w-3.5 h-3.5" />
                        {t.devices.revokeBtn}
                      </button>
                    </div>
                  }
                />
              );
            })
          )}
        </SettingsGroup>
      </div>

      {pendingIncoming.length > 0 && (
        <div id="setting-pending-files" className={hl("setting-pending-files")}>
          <SettingsGroup
            title={t.devices.pendingIncomingTitle}
            subtitle={t.devices.pendingIncomingDesc}
          >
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
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={() => onRejectIncomingFile(xf.peer_host_id, xf.transfer_id)}
                      className="rounded-lg border border-[var(--border-hairline)] px-2.5 py-1.5 text-[12px] font-medium"
                    >
                      {t.devices.rejectFileBtn}
                    </button>
                    <button
                      type="button"
                      onClick={() => onAcceptIncomingFile(xf.peer_host_id, xf.transfer_id)}
                      className="rounded-lg bg-[var(--accent)] text-white px-2.5 py-1.5 text-[12px] font-medium"
                    >
                      {t.devices.acceptFileBtn}
                    </button>
                  </div>
                }
              />
            ))}
          </SettingsGroup>
        </div>
      )}

      {/* 4. Recent File Transfers */}
      {recentTransfers.length > 0 && (
        <div id="setting-transfers" className={hl("setting-transfers")}>
          <SettingsGroup
            title={t.devices.recentTransfersTitle}
            subtitle={t.devices.recentTransfersDesc}
          >
            {recentTransfers.slice(0, 6).map((xf) => {
              const badge = renderTransferStatus(xf);
              return (
                <SettingsRow
                  key={`${xf.direction}-${xf.transfer_id}`}
                  title={
                    <div className="flex items-center gap-2">
                      <span className="truncate max-w-[320px]">{xf.file_name}</span>
                      <span className="font-mono text-[11px] text-[var(--text-secondary)]">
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
        </div>
      )}

      {/* 5. macOS Apple P2P (AWDL) Direct Connection */}
      {snapshot.os === "MacOS" && (
        <div id="setting-awdl" className={hl("setting-awdl")}>
          <SettingsGroup title={t.devices.awdlSectionTitle}>
            <SettingsRow
              icon={<Radio className="w-4 h-4 text-[var(--accent)]" />}
              title={t.devices.awdlTitle}
              description={t.devices.awdlDesc}
              right={
                <AppleSwitch
                  checked={Boolean(snapshot.awdl_enabled)}
                  onChange={onToggleAwdl}
                />
              }
            />
          </SettingsGroup>
        </div>
      )}

      {/* 6. Manual IP Connection */}
      <div id="setting-manual-ip" className={hl("setting-manual-ip")}>
        <SettingsGroup title={t.devices.manualTitle} subtitle={t.devices.manualDesc}>
          <div className="p-4 space-y-3">
            <form onSubmit={handleConnectSubmit} className="flex items-center gap-2">
              <div className="relative flex-1">
                <Globe className="w-4 h-4 text-[var(--text-tertiary)] absolute left-3 top-1/2 -translate-y-1/2" />
                <input
                  type="text"
                  value={manualIp}
                  onChange={(e) => setManualIp(e.target.value)}
                  placeholder={t.devices.manualPlaceholder}
                  className="w-full rounded-lg bg-[var(--bg-input)] border border-[var(--border-hairline)] focus:border-[var(--accent)] pl-9 pr-3 py-2 text-[13px] text-[var(--text-primary)] placeholder:text-[var(--text-tertiary)] focus:outline-none"
                />
              </div>
              <button
                type="submit"
                disabled={!manualIp.trim()}
                className="inline-flex items-center gap-1.5 rounded-lg bg-[var(--accent)] hover:bg-[var(--accent-hover)] disabled:opacity-40 text-white text-[13px] font-medium px-4 py-2 transition cursor-pointer"
              >
                <Plus className="w-4 h-4" />
                {t.devices.connectBtn}
              </button>
            </form>

            {dialIssue && (
              <p role="alert" className="text-[13px] text-[var(--amber)]">
                {dialIssue.address} · {mismatchHint(dialIssue.remote_version)}
              </p>
            )}

            {snapshot.manual_peers && snapshot.manual_peers.length > 0 && (
              <div className="flex flex-wrap items-center gap-1.5 pt-1">
                <span className="text-[11px] text-[var(--text-secondary)] mr-1">
                  {t.devices.savedManual}:
                </span>
                {snapshot.manual_peers.map((addr) => (
                  <span
                    key={addr}
                    className="font-mono text-[11px] px-2 py-0.5 rounded-md bg-[var(--bg-input)] text-[var(--text-primary)] border border-[var(--border-hairline)]"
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
  );
};
