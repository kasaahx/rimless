import React, { useEffect, useState } from "react";
import {
  Activity,
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Download,
  Power,
  RefreshCw,
  Shield,
  Sparkles,
} from "lucide-react";
import { version as appVersion } from "../../package.json";
import { COPY, type Locale } from "../i18n";
import { openReleases, type SafetyPatch } from "../api";
import type { DaemonStatusSnapshot, InputActivitySummary, LogEntrySummary } from "../types";
import { ActivityLogsView } from "./ActivityLogsView";
import { AppleSwitch, PageHeader, SettingsGroup, SettingsRow } from "./AppleControls";

function formatUptime(secs: number): string {
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  if (h > 0) return `${h}h ${m}m`;
  if (m > 0) return `${m}m`;
  return `${secs}s`;
}

interface GeneralSafetyViewProps {
  autoCheck: boolean;
  onAutoCheck: (enabled: boolean) => void;
  locale: Locale;
  inTauri: boolean;
  snapshot: DaemonStatusSnapshot;
  daemonOnline: boolean;
  autostartEnabled: boolean | null;
  autostartBusy: boolean;
  highlightId: string | null;
  onUpdateSafety: (opts: SafetyPatch) => void;
  onRequestAccessibility: () => void;
  onOpenInputMonitoring: () => void;
  onStartDaemon: () => void | Promise<void>;
  onStopDaemon: () => void | Promise<void>;
  onToggleAutostart: (enabled: boolean) => void | Promise<void>;
  onInstallAutostart: () => void | Promise<void>;
  onExportDiagnostics: () => Promise<void>;
  onFetchLogs: (sinceSeq?: number) => Promise<LogEntrySummary[] | null>;
  onClearLogs: () => Promise<boolean>;
  onFetchInputActivity: (sinceSeq: number, enableCapture: boolean) => Promise<InputActivitySummary[]>;
}

export const GeneralSafetyView: React.FC<GeneralSafetyViewProps> = ({
  autoCheck,
  onAutoCheck,
  locale,
  inTauri,
  snapshot,
  daemonOnline,
  autostartEnabled,
  autostartBusy,
  highlightId,
  onUpdateSafety,
  onRequestAccessibility,
  onOpenInputMonitoring,
  onStartDaemon,
  onStopDaemon,
  onToggleAutostart,
  onInstallAutostart,
  onExportDiagnostics,
  onFetchLogs,
  onClearLogs,
  onFetchInputActivity,
}) => {
  const t = COPY[locale];
  const zh = locale === "zh";
  const isMac = snapshot.os === "MacOS";
  const inputMonOk = snapshot.input_monitoring_trusted ?? true;
  const captureOk = snapshot.capture_active ?? true;
  const [releaseError, setReleaseError] = useState(false);
  const [logsOpen, setLogsOpen] = useState(false);
  const [serviceBusy, setServiceBusy] = useState(false);

  useEffect(() => {
    if (highlightId === "setting-activity") {
      setLogsOpen(true);
    }
  }, [highlightId]);

  const hl = (id: string) => (highlightId === id ? "setting-highlight" : "");

  const statusPill = (ok: boolean, okText: string, badText: string) => (
    <span
      className={`inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium ${
        ok
          ? "bg-[var(--green-soft)] text-[var(--green)]"
          : "bg-[var(--amber-soft)] text-[var(--amber)]"
      }`}
    >
      {ok ? <CheckCircle2 className="w-3 h-3" /> : <AlertTriangle className="w-3 h-3" />}
      {ok ? okText : badText}
    </span>
  );

  return (
    <div className="max-w-[820px] mx-auto space-y-5 pb-8">
      <PageHeader title={t.general.title} subtitle={t.general.subtitle} />

      {/* 1. Permissions & Capture */}
      <div id="setting-permissions" className={hl("setting-permissions")}>
        <SettingsGroup title={t.general.permissionsTitle}>
          {isMac && (
            <>
              <SettingsRow
                icon={<Shield className="w-4 h-4" />}
                title={t.general.axLabel}
                right={
                  <div className="flex items-center gap-2">
                    {statusPill(snapshot.accessibility_trusted, t.general.granted, t.general.missing)}
                    {!snapshot.accessibility_trusted && (
                      <button
                        type="button"
                        onClick={onRequestAccessibility}
                        className="rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[11.5px] font-medium px-2.5 py-1 transition cursor-pointer"
                      >
                        {t.general.openSettings}
                      </button>
                    )}
                  </div>
                }
              />

              <SettingsRow
                icon={<Shield className="w-4 h-4" />}
                title={t.general.inputLabel}
                right={
                  <div className="flex items-center gap-2">
                    {statusPill(inputMonOk, t.general.granted, t.general.missing)}
                    {!inputMonOk && (
                      <button
                        type="button"
                        onClick={onOpenInputMonitoring}
                        className="rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-[11.5px] font-medium px-2.5 py-1 transition cursor-pointer"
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
              icon={<Shield className="w-4 h-4" />}
              title={t.general.elevatedLabel}
              description={
                !snapshot.elevated
                  ? zh
                    ? "控制管理员权限应用（如任务管理器）需安装提权自启任务并在下次登录生效。"
                    : "Controlling elevated apps requires enabling elevated login startup (takes effect on next sign-in)."
                  : undefined
              }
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
                      disabled={autostartBusy}
                      onClick={onInstallAutostart}
                      className="rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] disabled:opacity-50 text-white text-[11.5px] font-medium px-2.5 py-1 transition cursor-pointer"
                    >
                      {t.general.enableElevatedBtn}
                    </button>
                  )}
                </div>
              }
            />
          )}

          <SettingsRow
            icon={<Sparkles className="w-4 h-4" />}
            title={t.general.captureLabel}
            right={statusPill(captureOk, t.general.active, t.general.inactive)}
          />
        </SettingsGroup>
      </div>

      {/* 2. Startup & Service */}
      <div id="setting-autostart" className={hl("setting-autostart")}>
        <SettingsGroup title={t.general.serviceTitle}>
          <SettingsRow
            title={zh ? "登录时自动启动 Rimless" : "Launch Rimless at login"}
            description={
              autostartEnabled === null
                ? zh
                  ? "正在检查系统自启状态…"
                  : "Checking system login startup status…"
                : autostartEnabled
                ? zh
                  ? "已开启系统开机自启（含后台跨屏服务）。"
                  : "System login startup is enabled."
                : zh
                ? "开启后开机自动在后台启动跨屏服务。"
                : "Automatically start Rimless in the background when you sign in."
            }
            right={
              <AppleSwitch
                checked={Boolean(autostartEnabled)}
                disabled={autostartBusy || autostartEnabled === null}
                onChange={onToggleAutostart}
              />
            }
          />

          <SettingsRow
            title={t.general.startMinimizedLabel}
            right={
              <AppleSwitch
                checked={Boolean(snapshot.start_minimized)}
                onChange={(v) => onUpdateSafety({ startMinimized: v })}
              />
            }
          />

          <div className="px-4 py-3 flex flex-wrap items-center justify-end gap-2">
            <button
              type="button"
              disabled={serviceBusy}
              onClick={() => {
                setServiceBusy(true);
                Promise.resolve(onStartDaemon()).finally(() => setServiceBusy(false));
              }}
              className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] disabled:opacity-50 text-[var(--text-primary)] text-[12px] font-medium px-3 py-1.5 transition cursor-pointer"
            >
              <RefreshCw className="w-3.5 h-3.5 text-[var(--text-secondary)]" />
              {daemonOnline ? t.general.restartDaemon : t.general.startDaemon}
            </button>

            {daemonOnline && (
              <button
                type="button"
                disabled={serviceBusy}
                onClick={() => {
                  setServiceBusy(true);
                  Promise.resolve(onStopDaemon()).finally(() => setServiceBusy(false));
                }}
                className="inline-flex items-center gap-1.5 rounded-lg bg-[var(--red-soft)] text-[var(--red)] disabled:opacity-50 text-[12px] font-medium px-3 py-1.5 transition hover:opacity-85 cursor-pointer"
              >
                <Power className="w-3.5 h-3.5" />
                {t.general.stopDaemon}
              </button>
            )}
          </div>
        </SettingsGroup>
      </div>

      {/* 3. Host Identity, Version & Diagnostics */}
      <SettingsGroup title={zh ? "本机、更新与诊断" : "Host, Updates & Diagnostics"}>
        <div className="grid grid-cols-3 gap-3 px-4 py-3 text-[12px]">
          <div>
            <div className="text-[11px] text-[var(--text-tertiary)]">{t.general.localHost}</div>
            <div className="font-mono text-[var(--text-primary)] mt-0.5 truncate">
              {snapshot.host_id || "—"}
            </div>
          </div>
          <div>
            <div className="text-[11px] text-[var(--text-tertiary)]">{t.general.fingerprint}</div>
            <div className="font-mono text-[var(--text-primary)] mt-0.5 truncate">
              {snapshot.fingerprint ? snapshot.fingerprint.slice(0, 16) : "—"}
            </div>
          </div>
          <div>
            <div className="text-[11px] text-[var(--text-tertiary)]">{t.general.uptime}</div>
            <div className="font-mono text-[var(--text-primary)] mt-0.5">
              {formatUptime(snapshot.uptime_secs)}
            </div>
          </div>
        </div>

        <SettingsRow
          title={zh ? "自动检查更新" : "Automatically check for updates"}
          description={
            zh
              ? "设置窗口打开时每天最多查询一次 GitHub，仅提醒，不自动下载。"
              : "Check GitHub at most once a day while settings are open. No automatic downloads."
          }
          right={<AppleSwitch checked={autoCheck} onChange={onAutoCheck} />}
        />

        <SettingsRow
          title={`Rimless v${appVersion} · ${zh ? "协议" : "Protocol"} v${snapshot.protocol_version ?? "—"}`}
          description={
            releaseError
              ? "https://github.com/kasaahx/rimless/releases"
              : daemonOnline && snapshot.version && snapshot.version !== appVersion
              ? zh
                ? `后台服务为 v${snapshot.version}，请重启应用以对齐版本。`
                : `Daemon is on v${snapshot.version}. Restart Rimless.`
              : undefined
          }
          right={
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={onExportDiagnostics}
                className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-primary)] text-[12px] font-medium px-2.5 py-1.5 transition cursor-pointer"
              >
                <Download className="w-3.5 h-3.5 text-[var(--text-secondary)]" />
                {t.general.exportDiag}
              </button>
              <button
                type="button"
                onClick={() => {
                  setReleaseError(false);
                  void openReleases().catch(() => setReleaseError(true));
                }}
                className="rounded-lg bg-[var(--bg-input)] hover:opacity-85 text-[var(--text-primary)] text-[12px] font-medium px-2.5 py-1.5 transition cursor-pointer"
              >
                {zh ? "发布页" : "Releases"}
              </button>
            </div>
          }
        />

        {/* 4. Collapsible Logs & Live Input Diagnostics Drawer */}
        <div id="setting-activity" className={hl("setting-activity")}>
          <button
            type="button"
            onClick={() => setLogsOpen((v) => !v)}
            className="w-full flex items-center justify-between px-4 py-3 text-left hover:bg-[var(--bg-card-subtle)] transition cursor-pointer"
          >
            <div className="flex items-center gap-2.5">
              <Activity className="w-4 h-4 text-[var(--text-secondary)]" />
              <div>
                <div className="text-[13px] font-medium text-[var(--text-primary)]">
                  {zh ? "运行日志与实时输入监视" : "Activity Logs & Live Input Inspector"}
                </div>
                <div className="text-[11.5px] text-[var(--text-secondary)]">
                  {zh
                    ? "排查连接、跨屏或按键映射问题时展开查看"
                    : "Expand to inspect daemon logs and live pointer/key translation"}
                </div>
              </div>
            </div>
            {logsOpen ? (
              <ChevronDown className="w-4 h-4 text-[var(--text-secondary)]" />
            ) : (
              <ChevronRight className="w-4 h-4 text-[var(--text-secondary)]" />
            )}
          </button>

          {logsOpen && (
            <div className="p-3 border-t border-[var(--border-hairline)] bg-[var(--bg-card-subtle)]">
              <ActivityLogsView
                locale={locale}
                snapshot={snapshot}
                inTauri={inTauri}
                onFetchLogs={onFetchLogs}
                onClearLogs={onClearLogs}
                onFetchInputActivity={onFetchInputActivity}
              />
            </div>
          )}
        </div>
      </SettingsGroup>
    </div>
  );
};
