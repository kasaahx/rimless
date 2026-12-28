import React, { useEffect, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Copy,
  Download,
  Power,
  RefreshCw,
  Shield,
  Sparkles,
  Terminal,
  Trash2,
} from "lucide-react";
import { version as appVersion } from "../../package.json";
import { COPY, type Locale } from "../i18n";
import { openReleases, type SafetyPatch } from "../api";
import type { DaemonStatusSnapshot, LogEntrySummary } from "../types";
import { AppleSegmented, AppleSwitch, SettingsGroup, SettingsRow } from "./AppleControls";

function formatUptime(secs: number): string {
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  if (h > 0) return `${h}h ${m}m`;
  if (m > 0) return `${m}m`;
  return `${secs}s`;
}

interface GeneralSafetyViewProps {
  locale: Locale;
  snapshot: DaemonStatusSnapshot;
  daemonOnline: boolean;
  highlightId: string | null;
  onUpdateSafety: (opts: SafetyPatch) => void;
  onRequestAccessibility: () => void;
  onOpenInputMonitoring: () => void;
  onStartDaemon: () => void;
  onStopDaemon: () => void;
  onInstallAutostart: () => void;
  onUninstallAutostart: () => void;
  onFetchLogs: () => Promise<LogEntrySummary[]>;
  onExportDiagnostics: () => Promise<void>;
}

export const GeneralSafetyView: React.FC<GeneralSafetyViewProps> = ({
  locale,
  snapshot,
  daemonOnline,
  highlightId,
  onUpdateSafety,
  onRequestAccessibility,
  onOpenInputMonitoring,
  onStartDaemon,
  onStopDaemon,
  onInstallAutostart,
  onUninstallAutostart,
  onFetchLogs,
  onExportDiagnostics,
}) => {
  const t = COPY[locale];
  const isMac = snapshot.os === "MacOS";
  const inputMonOk = snapshot.input_monitoring_trusted ?? true;
  const captureOk = snapshot.capture_active ?? true;
  const [releaseError, setReleaseError] = useState(false);
  const [logsOpen, setLogsOpen] = useState(highlightId === "setting-logs");
  const [logs, setLogs] = useState<LogEntrySummary[]>([]);
  const [logLevelFilter, setLogLevelFilter] = useState<"ALL" | "INFO" | "WARN" | "ERROR">("ALL");

  useEffect(() => {
    if (highlightId === "setting-logs") {
      setLogsOpen(true);
    }
  }, [highlightId]);

  useEffect(() => {
    if (!logsOpen) return;
    let cancelled = false;
    const load = async () => {
      const items = await onFetchLogs();
      if (!cancelled) setLogs(items);
    };
    load();
    const id = window.setInterval(load, 2000);
    return () => {
      cancelled = true;
      window.clearInterval(id);
    };
  }, [logsOpen, onFetchLogs]);

  const filteredLogs = logs.filter(
    (entry) => logLevelFilter === "ALL" || entry.level.toUpperCase() === logLevelFilter
  );

  const handleCopyLogs = async () => {
    const text = filteredLogs
      .map((e) => `[#${e.seq} ${e.level}] ${e.target} — ${e.message}`)
      .join("\n");
    try {
      await navigator.clipboard.writeText(text || "(empty)");
    } catch {
      // ignore
    }
  };

  const hl = (id: string) => (highlightId === id ? "setting-highlight" : "");

  const statusPill = (ok: boolean, okText: string, badText: string) => (
    <span
      className={`inline-flex items-center gap-1 rounded-full px-2.5 py-0.5 text-[11px] font-medium ${
        ok
          ? "bg-[var(--green-soft)] text-[var(--green)]"
          : "bg-[var(--amber-soft)] text-[var(--amber)]"
      }`}
    >
      {ok ? <CheckCircle2 className="w-3.5 h-3.5" /> : <AlertTriangle className="w-3.5 h-3.5" />}
      {ok ? okText : badText}
    </span>
  );

  return (
    <div className="max-w-[760px] mx-auto space-y-6 pb-8">
      <div>
        <h1 className="text-[22px] font-semibold tracking-tight text-[var(--text-primary)]">
          {t.general.title}
        </h1>
        <p className="text-[13px] text-[var(--text-secondary)] mt-0.5">{t.general.subtitle}</p>
      </div>

      <SettingsGroup title={locale === "zh" ? "版本与更新" : "Version and updates"}>
        <SettingsRow
          title={`Rimless ${appVersion} · ${locale === "zh" ? "协议" : "Protocol"} ${snapshot.protocol_version ?? "—"}`}
          description={releaseError ? "https://github.com/kasaahx/rimless/releases" :
            daemonOnline && snapshot.version !== appVersion ?
              (locale === "zh" ? `后台服务仍是 v${snapshot.version}，请完全退出并重启 Rimless。` :
               `The daemon is still on v${snapshot.version}. Quit and restart Rimless.`) :
            locale === "zh" ? "在浏览器中查看 GitHub 发布页。两端需使用相同的协议版本。" :
            "Open GitHub Releases in your browser. Both computers need the same protocol version."}
          right={<button type="button"
            className="rounded-lg bg-[var(--bg-input)] text-[var(--text-primary)] text-[12px] font-medium px-3 py-1.5 cursor-pointer"
            onClick={() => { setReleaseError(false); void openReleases().catch(() => setReleaseError(true)); }}>
            {locale === "zh" ? "检查更新" : "Check for updates"}
          </button>}
        />
      </SettingsGroup>

      {/* 1. Permissions & Engine Health */}
      <div id="setting-permissions" className={hl("setting-permissions")}>
        <SettingsGroup title={t.general.permissionsTitle}>
          {isMac && (
            <>
              <SettingsRow
                icon={<Shield className="w-4 h-4 text-[var(--accent)]" />}
                title={t.general.axLabel}
                description={t.general.axDesc}
                right={
                  <div className="flex items-center gap-2">
                    {statusPill(snapshot.accessibility_trusted, t.general.granted, t.general.missing)}
                    {!snapshot.accessibility_trusted && (
                      <button
                        type="button"
                        onClick={onRequestAccessibility}
                        className="rounded-lg bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[12px] font-medium px-2.5 py-1 transition cursor-pointer"
                      >
                        {t.general.openSettings}
                      </button>
                    )}
                  </div>
                }
              />

              <SettingsRow
                icon={<Shield className="w-4 h-4 text-[var(--accent)]" />}
                title={t.general.inputLabel}
                description={t.general.inputDesc}
                right={
                  <div className="flex items-center gap-2">
                    {statusPill(inputMonOk, t.general.granted, t.general.missing)}
                    {!inputMonOk && (
                      <button
                        type="button"
                        onClick={onOpenInputMonitoring}
                        className="rounded-lg bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[12px] font-medium px-2.5 py-1 transition cursor-pointer"
                      >
                        {t.general.openSettings}
                      </button>
                    )}
                  </div>
                }
              />
            </>
          )}

          {!isMac && (
            <SettingsRow
              icon={<Shield className="w-4 h-4 text-[var(--accent)]" />}
              title={t.general.elevatedLabel}
              description={t.general.elevatedDesc}
              right={
                <div className="flex items-center gap-2">
                  {statusPill(
                    Boolean(snapshot.elevated),
                    t.general.elevatedOk,
                    t.general.elevatedStandard
                  )}
                  {!snapshot.elevated && (
                    <button
                      type="button"
                      onClick={onInstallAutostart}
                      className="rounded-lg bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[12px] font-medium px-2.5 py-1 transition cursor-pointer"
                    >
                      {t.general.enableElevatedBtn}
                    </button>
                  )}
                </div>
              }
            />
          )}

          <SettingsRow
            icon={<Sparkles className="w-4 h-4 text-[var(--accent)]" />}
            title={t.general.captureLabel}
            description={captureOk ? t.general.captureDesc : t.general.captureInactiveDesc}
            right={statusPill(captureOk, t.general.active, t.general.inactive)}
          />
        </SettingsGroup>
      </div>

      {/* 2. Startup, Tray & Service Controls */}
      <div id="setting-autostart" className={hl("setting-autostart")}>
        <SettingsGroup title={t.general.serviceTitle}>
          <SettingsRow
            title={t.general.startMinimizedLabel}
            description={t.general.startMinimizedDesc}
            right={
              <AppleSwitch
                checked={Boolean(snapshot.start_minimized)}
                onChange={(v) => onUpdateSafety({ startMinimized: v })}
              />
            }
          />

          <div className="px-4 py-3.5 flex flex-wrap items-center gap-2">
            <button
              type="button"
              onClick={onInstallAutostart}
              className="inline-flex items-center gap-1.5 rounded-lg bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[12px] font-medium px-3.5 py-2 transition cursor-pointer"
            >
              <Sparkles className="w-3.5 h-3.5" />
              {t.general.autostartInstall}
            </button>

            <button
              type="button"
              onClick={onUninstallAutostart}
              className="inline-flex items-center gap-1.5 rounded-lg bg-[var(--bg-input)] hover:opacity-85 text-[var(--text-primary)] text-[12px] font-medium px-3 py-2 transition cursor-pointer"
            >
              <Trash2 className="w-3.5 h-3.5 text-[var(--text-secondary)]" />
              {t.general.autostartUninstall}
            </button>

            <div className="flex-1" />

            <button
              type="button"
              onClick={onStartDaemon}
              className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-primary)] text-[12px] font-medium px-3 py-2 transition cursor-pointer"
            >
              <RefreshCw className="w-3.5 h-3.5 text-[var(--text-secondary)]" />
              {daemonOnline ? t.general.restartDaemon : t.general.startDaemon}
            </button>

            {daemonOnline && (
              <button
                type="button"
                onClick={onStopDaemon}
                className="inline-flex items-center gap-1.5 rounded-lg bg-[var(--red-soft)] text-[var(--red)] text-[12px] font-medium px-3 py-2 transition hover:opacity-85 cursor-pointer"
              >
                <Power className="w-3.5 h-3.5" />
                {t.general.stopDaemon}
              </button>
            )}
          </div>
        </SettingsGroup>
      </div>

      {/* 3. Unified Technical Connection Info, Live Logs & Redacted Diagnostics */}
      <div id="setting-logs" className={hl("setting-logs")}>
        <SettingsGroup>
          <button
            type="button"
            onClick={() => setLogsOpen((v) => !v)}
            className="w-full flex items-center justify-between px-4 py-3.5 text-left hover:bg-[var(--bg-card-subtle)] transition cursor-pointer"
          >
            <div className="flex items-center gap-2.5">
              <Terminal className="w-4 h-4 text-[var(--accent)] shrink-0" />
              <div>
                <div className="text-[13px] font-medium text-[var(--text-primary)]">
                  {t.general.logsTitle}
                </div>
                <div className="text-[12px] text-[var(--text-secondary)]">
                  {t.general.logsDesc}
                </div>
              </div>
            </div>
            {logsOpen ? (
              <ChevronDown className="w-4 h-4 text-[var(--text-secondary)] shrink-0" />
            ) : (
              <ChevronRight className="w-4 h-4 text-[var(--text-secondary)] shrink-0" />
            )}
          </button>

          {logsOpen && (
            <div className="p-4 space-y-4 bg-[var(--bg-card-subtle)]">
              {/* Compact Technical Identity & Active Link Details */}
              <div className="rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] p-3 space-y-2.5 text-[12px]">
                <div className="grid grid-cols-3 gap-3">
                  <div>
                    <div className="text-[11px] text-[var(--text-tertiary)]">
                      {t.general.localHost}
                    </div>
                    <div className="font-mono text-[var(--text-primary)] mt-0.5 truncate">
                      {snapshot.host_id}
                    </div>
                  </div>
                  <div>
                    <div className="text-[11px] text-[var(--text-tertiary)]">
                      {t.general.fingerprint}
                    </div>
                    <div className="font-mono text-[var(--text-primary)] mt-0.5 truncate">
                      {snapshot.fingerprint.slice(0, 16)}
                    </div>
                  </div>
                  <div>
                    <div className="text-[11px] text-[var(--text-tertiary)]">
                      {t.general.uptime}
                    </div>
                    <div className="font-mono text-[var(--text-primary)] mt-0.5">
                      {formatUptime(snapshot.uptime_secs)}
                    </div>
                  </div>
                </div>

                {snapshot.peers.length > 0 && (
                  <div className="pt-2 border-t border-[var(--border-hairline)] space-y-1.5">
                    <div className="text-[11px] text-[var(--text-tertiary)]">
                      {t.general.linkDetailsTitle}
                    </div>
                    {snapshot.peers.map((p) => (
                      <div
                        key={p.host_id}
                        className="rounded-md bg-[var(--bg-card-subtle)] px-2.5 py-1.5 font-mono text-[11px] text-[var(--text-secondary)] flex flex-wrap items-center justify-between gap-2"
                      >
                        <span className="text-[var(--text-primary)] font-medium">
                          {p.host_name} ({p.host_id})
                        </span>
                        <span>
                          {p.transport}
                          {p.interface_name ? ` (${p.interface_name})` : ""} · SAS {p.sas_code} ·
                          UDP {p.udp_datagrams_sent}/{p.udp_datagrams_received}
                        </span>
                      </div>
                    ))}
                  </div>
                )}
              </div>

              {/* Log Controls */}
              <div className="flex flex-wrap items-center justify-between gap-2">
                <AppleSegmented<"ALL" | "INFO" | "WARN" | "ERROR">
                  value={logLevelFilter}
                  onChange={setLogLevelFilter}
                  options={[
                    { value: "ALL", label: "ALL" },
                    { value: "INFO", label: "INFO" },
                    { value: "WARN", label: "WARN" },
                    { value: "ERROR", label: "ERROR" },
                  ]}
                />
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    onClick={async () => setLogs(await onFetchLogs())}
                    className="inline-flex items-center gap-1 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-primary)] text-[11.5px] font-medium px-2.5 py-1.5 transition cursor-pointer"
                  >
                    <RefreshCw className="w-3.5 h-3.5" />
                    {t.general.refreshLogs}
                  </button>
                  <button
                    type="button"
                    onClick={handleCopyLogs}
                    className="inline-flex items-center gap-1 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-primary)] text-[11.5px] font-medium px-2.5 py-1.5 transition cursor-pointer"
                  >
                    <Copy className="w-3.5 h-3.5" />
                    {t.general.copyLogs}
                  </button>
                  <button
                    type="button"
                    onClick={onExportDiagnostics}
                    className="inline-flex items-center gap-1 rounded-lg bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[11.5px] font-medium px-3 py-1.5 transition cursor-pointer"
                  >
                    <Download className="w-3.5 h-3.5" />
                    {t.general.exportDiag}
                  </button>
                </div>
              </div>

              {/* Live Log Console */}
              <div className="rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] p-3 max-h-[240px] overflow-y-auto font-mono text-[11px] leading-relaxed space-y-1">
                {filteredLogs.length === 0 ? (
                  <div className="text-[var(--text-tertiary)] text-center py-6">
                    {locale === "zh" ? "暂无匹配日志" : "No log entries yet"}
                  </div>
                ) : (
                  filteredLogs.map((entry) => {
                    const lvl = entry.level.toUpperCase();
                    const tone =
                      lvl === "ERROR"
                        ? "text-[var(--red)]"
                        : lvl === "WARN"
                        ? "text-[var(--amber)]"
                        : "text-[var(--accent)]";
                    return (
                      <div key={entry.seq} className="break-all">
                        <span className="text-[var(--text-tertiary)] mr-1.5">#{entry.seq}</span>
                        <span className={`font-semibold mr-1.5 ${tone}`}>{lvl}</span>
                        <span className="text-[var(--text-secondary)] mr-1.5">{entry.target}</span>
                        <span className="text-[var(--text-primary)]">{entry.message}</span>
                      </div>
                    );
                  })
                )}
              </div>
            </div>
          )}
        </SettingsGroup>
      </div>
    </div>
  );
};
