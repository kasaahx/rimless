import React, { useState } from "react";
import {
  AlertTriangle,
  Check,
  ChevronDown,
  ChevronRight,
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
  RemotePeerSummary,
} from "../types";
import { SettingsGroup, SettingsRow } from "./AppleControls";

interface DevicesViewProps {
  locale: Locale;
  snapshot: DaemonStatusSnapshot;
  onSwitchHost: (targetHostId: string) => void;
  onSavePairCode: (code: string) => void;
  onConnectPeer: (addr: string) => void;
  onApprovePeer: (hostId: string) => void;
  onRejectPeer: (hostId: string) => void;
  onRevokePeer: (hostId: string) => void;
  onPickAndSendFile: (targetHostId: string) => void;
}

function formatPairCode(code: string): string {
  const digits = code.replace(/\s+/g, "");
  if (digits.length === 6) {
    return `${digits.slice(0, 3)} ${digits.slice(3)}`;
  }
  return code || "------";
}

function formatUptime(secs: number): string {
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  if (h > 0) return `${h}h ${m}m`;
  if (m > 0) return `${m}m`;
  return `${secs}s`;
}

export const DevicesView: React.FC<DevicesViewProps> = ({
  locale,
  snapshot,
  onSwitchHost,
  onSavePairCode,
  onConnectPeer,
  onApprovePeer,
  onRejectPeer,
  onRevokePeer,
  onPickAndSendFile,
}) => {
  const t = COPY[locale];
  const pendingPeers: PendingPeerSummary[] = snapshot.pending_peers ?? [];
  const recentTransfers: FileTransferSummary[] = snapshot.recent_transfers ?? [];
  const currentCode = snapshot.pair_code ?? "123456";
  const [copied, setCopied] = useState(false);
  const [editingCode, setEditingCode] = useState(false);
  const [draftCode, setDraftCode] = useState(currentCode);
  const [manualIp, setManualIp] = useState("");
  const [diagOpen, setDiagOpen] = useState(false);

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(currentCode);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    } catch {
      // Fallback ignored in restricted webview contexts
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
      ms < 5
        ? t.devices.qualityExcellent
        : ms < 20
        ? t.devices.qualityGood
        : t.devices.qualityFair;
    const tone =
      ms < 20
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

      {/* Hero Pairing Code Card */}
      <SettingsGroup>
        <div className="p-5 flex flex-wrap items-center justify-between gap-4">
          <div className="space-y-1">
            <div className="flex items-center gap-2 text-[13px] font-semibold text-[var(--text-primary)]">
              <ShieldCheck className="w-4 h-4 text-[var(--accent)]" />
              {t.devices.pairCodeTitle}
            </div>
            <p className="text-[12px] text-[var(--text-secondary)] max-w-[380px]">
              {t.devices.pairCodeDesc}
            </p>
          </div>

          {!editingCode ? (
            <div className="flex items-center gap-2.5">
              <div className="rounded-xl bg-[var(--bg-input)] border border-[var(--border-hairline)] px-4 py-2 font-mono text-[24px] font-semibold tracking-[0.14em] text-[var(--text-primary)]">
                {formatPairCode(currentCode)}
              </div>
              <div className="flex flex-col gap-1.5">
                <button
                  type="button"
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

      {/* Pending Pairing Approvals (Local confirmation prevents 6-digit LAN brute-force) */}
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
                    SAS {formatPairCode(p.sas_code)}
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
                  <span>·</span>
                  <span className="font-mono text-[11px]">fp:{p.fingerprint}</span>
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

      {/* Connected Devices */}
      <SettingsGroup title={t.devices.connectedDevices}>
        {snapshot.peers.length === 0 ? (
          <div className="p-6 flex flex-col items-center text-center space-y-3">
            <div className="w-11 h-11 rounded-full bg-[var(--accent-soft)] flex items-center justify-center text-[var(--accent)]">
              <Radio className="w-5 h-5 animate-pulse" />
            </div>
            <div className="text-[14px] font-semibold text-[var(--text-primary)]">
              {t.devices.noDevicesTitle}
            </div>
            <ol className="text-[12px] text-[var(--text-secondary)] space-y-1.5 text-left max-w-[440px] list-decimal list-inside">
              {t.devices.noDevicesSteps.map((step, i) => (
                <li key={i}>{step}</li>
              ))}
            </ol>
          </div>
        ) : (
          snapshot.peers.map((peer) => {
            const isActive = snapshot.active_target_host_id === peer.host_id;
            const linkLabel =
              peer.transport.toLowerCase().includes("awdl")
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
                      onClick={() => onPickAndSendFile(peer.host_id)}
                      className="inline-flex items-center gap-1 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-primary)] px-2.5 py-1.5 text-[12px] font-medium transition cursor-pointer"
                    >
                      <FileUp className="w-3.5 h-3.5 text-[var(--accent)]" />
                      {t.devices.sendFileBtn}
                    </button>
                    <button
                      type="button"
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

      {/* Recent Cross-Screen File Transfers */}
      {recentTransfers.length > 0 && (
        <SettingsGroup
          title={t.devices.recentTransfersTitle}
          subtitle={t.devices.recentTransfersDesc}
        >
          {recentTransfers.slice(0, 6).map((xf) => (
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
              description={xf.saved_path ?? `${xf.direction} · ${xf.peer_host_id}`}
              right={
                <span
                  className={`text-[11px] font-medium px-2 py-0.5 rounded-full ${
                    xf.status === "completed" || xf.status === "sending"
                      ? "bg-[var(--green-soft)] text-[var(--green)]"
                      : xf.status.startsWith("failed") || xf.status.startsWith("aborted")
                      ? "bg-[var(--red)]/15 text-[var(--red)]"
                      : "bg-[var(--accent-soft)] text-[var(--accent)]"
                  }`}
                >
                  {xf.status}
                </span>
              }
            />
          ))}
        </SettingsGroup>
      )}

      {/* Manual IP Connection */}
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

      {/* Collapsible Technical Diagnostics (Hidden by default for clean Apple UX) */}
      <SettingsGroup>
        <button
          type="button"
          onClick={() => setDiagOpen((v) => !v)}
          className="w-full flex items-center justify-between px-4 py-3 text-left hover:bg-[var(--bg-card-subtle)] transition cursor-pointer"
        >
          <div>
            <div className="text-[13px] font-medium text-[var(--text-primary)]">
              {t.devices.diagnosticsTitle}
            </div>
            <div className="text-[12px] text-[var(--text-secondary)]">
              {t.devices.diagnosticsDesc}
            </div>
          </div>
          {diagOpen ? (
            <ChevronDown className="w-4 h-4 text-[var(--text-secondary)]" />
          ) : (
            <ChevronRight className="w-4 h-4 text-[var(--text-secondary)]" />
          )}
        </button>

        {diagOpen && (
          <div className="px-4 py-3.5 bg-[var(--bg-card-subtle)] space-y-3 text-[12px]">
            <div className="grid grid-cols-3 gap-3">
              <div>
                <div className="text-[11px] text-[var(--text-tertiary)]">{t.devices.localHost}</div>
                <div className="font-mono text-[var(--text-primary)] mt-0.5 truncate">
                  {snapshot.host_id}
                </div>
              </div>
              <div>
                <div className="text-[11px] text-[var(--text-tertiary)]">
                  {t.devices.fingerprint}
                </div>
                <div className="font-mono text-[var(--text-primary)] mt-0.5 truncate">
                  {snapshot.fingerprint.slice(0, 16)}
                </div>
              </div>
              <div>
                <div className="text-[11px] text-[var(--text-tertiary)]">{t.devices.uptime}</div>
                <div className="font-mono text-[var(--text-primary)] mt-0.5">
                  {formatUptime(snapshot.uptime_secs)}
                </div>
              </div>
            </div>

            {snapshot.peers.map((p) => (
              <div
                key={p.host_id}
                className="rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] p-3 font-mono text-[11px] text-[var(--text-secondary)] space-y-1"
              >
                <div className="flex items-center justify-between text-[var(--text-primary)] font-semibold">
                  <span>
                    {p.host_name} ({p.host_id})
                  </span>
                  <span>SAS {p.sas_code}</span>
                </div>
                <div>
                  transport={p.transport}
                  {p.interface_name ? ` (${p.interface_name})` : ""} · udp tx/rx=
                  {p.udp_datagrams_sent}/{p.udp_datagrams_received} · replay_drops=
                  {p.udp_replay_drops} · auth_err={p.udp_auth_failures}
                </div>
              </div>
            ))}
          </div>
        )}
      </SettingsGroup>
    </div>
  );
};
