import React, { useEffect, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  Download,
  FolderOpen,
  Power,
  RefreshCw,
  RotateCcw,
  Shield,
  Sparkles,
  Trash2,
} from "lucide-react";
import { version as appVersion } from "../../package.json";
import { COPY, type Locale } from "../i18n";
import { openReleases, type SafetyPatch } from "../api";
import type { DaemonStatusSnapshot } from "../types";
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
  snapshot: DaemonStatusSnapshot;
  daemonOnline: boolean;
  autostartEnabled: boolean | null;
  autostartBusy: boolean;
  highlightId: string | null;
  onUpdateSafety: (opts: SafetyPatch) => void;
  onRequestAccessibility: () => void;
  onOpenInputMonitoring: () => void;
  onOpenScreenCapture: () => void;
  onStartDaemon: () => void | Promise<void>;
  onStopDaemon: () => void | Promise<void>;
  onRestartElevated: () => void | Promise<void>;
  onToggleAutostart: (enabled: boolean) => void | Promise<void>;
  onInstallAutostart: () => void | Promise<void>;
  onExportDiagnostics: () => Promise<void>;
  onOpenConfigDir: () => void | Promise<void>;
  onResetSettings: () => Promise<void>;
  onResetLocalData: () => Promise<void>;
  onClearDataAndUninstall: () => Promise<void>;
}

type MaintenanceAction = "reset-settings" | "reset-data" | "uninstall";

export const GeneralSafetyView: React.FC<GeneralSafetyViewProps> = ({
  autoCheck,
  onAutoCheck,
  locale,
  snapshot,
  daemonOnline,
  autostartEnabled,
  autostartBusy,
  highlightId,
  onUpdateSafety,
  onRequestAccessibility,
  onOpenInputMonitoring,
  onOpenScreenCapture,
  onStartDaemon,
  onStopDaemon,
  onRestartElevated,
  onToggleAutostart,
  onInstallAutostart,
  onExportDiagnostics,
  onOpenConfigDir,
  onResetSettings,
  onResetLocalData,
  onClearDataAndUninstall,
}) => {
  const t = COPY[locale];
  const zh = locale === "zh";
  const isMac = snapshot.os === "MacOS";
  const inputMonOk = snapshot.input_monitoring_trusted ?? true;
  const captureOk = snapshot.capture_active ?? true;
  const [releaseError, setReleaseError] = useState(false);
  const [serviceBusy, setServiceBusy] = useState(false);
  const [confirmAction, setConfirmAction] = useState<MaintenanceAction | null>(null);
  const [maintenanceBusy, setMaintenanceBusy] = useState(false);

  useEffect(() => {
    if (!confirmAction || maintenanceBusy) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setConfirmAction(null);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [confirmAction, maintenanceBusy]);

  const handleConfirmMaintenance = async () => {
    if (!confirmAction || maintenanceBusy) return;
    setMaintenanceBusy(true);
    try {
      if (confirmAction === "reset-settings") {
        await onResetSettings();
      } else if (confirmAction === "reset-data") {
        await onResetLocalData();
      } else {
        await onClearDataAndUninstall();
      }
      setConfirmAction(null);
    } finally {
      setMaintenanceBusy(false);
    }
  };

  const confirmDialogCopy = (action: MaintenanceAction) => {
    if (action === "reset-settings") {
      return {
        tone: "neutral" as const,
        title: zh ? "确认恢复默认设置？" : "Reset settings to defaults?",
        summary: zh
          ? "这会把当前所有偏好配置还原到出厂默认状态，并短暂重启后台服务。"
          : "All preferences will be restored to factory defaults and the background service will briefly restart.",
        impacts: zh
          ? [
              "将被重置：键位映射、滚轮与触控板手势、切屏阻力、剪贴板、外观主题、屏幕布局微调及单机覆盖规则。",
              "将被保留：本机设备 ID、密钥、配对码、界面语言及所有已配对设备的信任关系（不会断联，无需重新配对）。",
            ]
          : [
              "Will reset: keymaps, scroll & trackpad gestures, edge resistance, clipboard, theme, display layout offsets, and per-device overrides.",
              "Will keep: device ID, cryptographic keys, pairing code, language, and all paired device trust relationships (no re-pairing needed).",
            ],
        confirmLabel: zh ? "恢复默认设置" : "Reset Settings",
      };
    }
    if (action === "reset-data") {
      return {
        tone: "amber" as const,
        title: zh ? "确认重置本机数据？" : "Reset all local data?",
        summary: zh
          ? "这会清理本机所有 Rimless 配置与配对记录，并生成全新设备身份重新初始化。"
          : "This clears all local Rimless configuration, keys, and pairings, then reinitializes with a brand-new device identity.",
        impacts: zh
          ? [
              "将被清除：配置文件（config.json）、本机密钥与身份（identity.json）、所有已配对设备、历史备份、本地日志及界面缓存。",
              "对其他设备的影响：本机将获得全新的设备 ID 和配对码，其他已配对电脑会断开连接，需要在对方移除旧设备后重新配对。",
              isMac
                ? "不受影响：开机自启与 macOS 系统权限（辅助功能 / 输入监控）会保持不变。"
                : "不受影响：已安装的开机自启任务与防火墙规则会保持不变。",
            ]
          : [
              "Will clear: config.json, cryptographic identity (identity.json), all paired devices, backups, local logs, and UI caches.",
              "Impact on other devices: this machine gets a new device ID and pairing code. Previously paired devices will disconnect and must remove the old entry and re-pair.",
              isMac
                ? "Unchanged: login startup and macOS Accessibility / Input Monitoring permissions remain intact."
                : "Unchanged: installed login startup task and firewall rule remain intact.",
            ],
        confirmLabel: zh ? "确认重置本机数据" : "Reset Local Data",
      };
    }
    return {
      tone: "danger" as const,
      title: zh ? "确认清理数据并卸载 Rimless？" : "Clear all data and uninstall Rimless?",
      summary: zh
        ? "此操作不可撤销：将清理本机所有相关数据与系统项，随后移除应用并立即退出。"
        : "This cannot be undone: all local data and system integrations will be removed, then the app will be uninstalled and quit.",
      impacts: zh
        ? [
            "将被清除：本机全部配置、密钥身份、已配对设备、历史备份、本地日志与界面缓存。",
            "将被移除：开机自启项、后台服务配置、Windows 防火墙规则及开始菜单快捷方式。",
            isMac
              ? "应用卸载：退出后自动将 Rimless.app 移至废纸篓（若目录受保护，系统会弹出密码确认）。"
              : "应用卸载：退出后自动拉起官方卸载程序，或自动清理应用安装目录。",
            isMac
              ? "系统提示：macOS 的「辅助功能 / 输入监控」权限条目受系统保护无法自动删去，如需彻底移除请在系统设置中手动点「−」号。"
              : "系统提示：若曾开启管理员权限自启任务，卸载过程中会弹出一次系统管理员（UAC）确认窗口。",
          ]
        : [
            "Will clear: all local configuration, cryptographic identity, paired devices, backups, logs, and UI caches.",
            "Will remove: login startup entries, background service registration, Windows firewall rules, and Start Menu shortcuts.",
            isMac
              ? "App removal: moves Rimless.app to Trash and quits (macOS may prompt for your password if needed)."
              : "App removal: launches the uninstaller or removes the install directory after quitting.",
            isMac
              ? "Note: macOS protects Accessibility & Input Monitoring entries; remove Rimless manually with the '−' button in System Settings if desired."
              : "Note: if elevated login startup was enabled, Windows will show a UAC prompt to remove the scheduled task and firewall rule.",
          ],
      confirmLabel: zh ? "清理并卸载" : "Clear & Uninstall",
    };
  };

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

              <SettingsRow
                icon={<Shield className="w-4 h-4" />}
                title={zh ? "录屏权限 (可选 · 按需抓窗)" : "Screen Recording (Optional · Window Grab)"}
                description={
                  zh
                    ? "普通键鼠跨屏无需此权限；仅在允许其他设备按需抓取本机窗口时开启。"
                    : "Not required for KVM; only needed if you allow peers to grab your active window."
                }
                right={
                  <div className="flex items-center gap-2">
                    {snapshot.screen_capture_trusted ? (
                      statusPill(true, t.general.granted, t.general.missing)
                    ) : (
                      <>
                        <span className="inline-flex items-center rounded-full px-2 py-0.5 text-[11px] font-medium bg-[var(--bg-input)] text-[var(--text-secondary)]">
                          {zh ? "未开启" : "Off"}
                        </span>
                        <button
                          type="button"
                          onClick={onOpenScreenCapture}
                          className="rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-primary)] text-[11.5px] font-medium px-2.5 py-1 transition cursor-pointer"
                        >
                          {t.general.openSettings}
                        </button>
                      </>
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
                    ? "控制管理员权限应用（如任务管理器）需要以管理员权限运行引擎，可立即提权重启或开启高权限自启。"
                    : "Controlling elevated apps (e.g. Task Manager) requires an elevated engine. Restart as Admin now or enable elevated startup."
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
                    <>
                      <button
                        type="button"
                        disabled={autostartBusy}
                        onClick={onRestartElevated}
                        className="rounded-md bg-[var(--accent)] hover:bg-[var(--accent-hover)] disabled:opacity-50 text-white text-[11.5px] font-medium px-2.5 py-1 transition cursor-pointer"
                      >
                        {t.general.restartElevatedBtn}
                      </button>
                      <button
                        type="button"
                        disabled={autostartBusy}
                        onClick={onInstallAutostart}
                        className="rounded-md border border-[var(--border-strong)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] disabled:opacity-50 text-[var(--text-primary)] text-[11.5px] font-medium px-2.5 py-1 transition cursor-pointer"
                      >
                        {t.general.enableElevatedBtn}
                      </button>
                    </>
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

      </SettingsGroup>

      {/* 4. Data & Maintenance */}
      <div id="setting-maintenance" className={hl("setting-maintenance")}>
        <SettingsGroup title={zh ? "数据与维护" : "Data & Maintenance"}>
          <SettingsRow
            icon={<FolderOpen className="w-4 h-4" />}
            title={zh ? "本机配置目录" : "Configuration Folder"}
            description={
              isMac
                ? zh
                  ? "查看 ~/.config/rimless 中的配置文件与身份密钥。"
                  : "Open ~/.config/rimless containing config and identity files."
                : zh
                ? "查看 %APPDATA%\\rimless 中的配置文件与身份密钥。"
                : "Open %APPDATA%\\rimless containing config and identity files."
            }
            right={
              <button
                type="button"
                disabled={maintenanceBusy}
                onClick={() => void onOpenConfigDir()}
                className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] disabled:opacity-50 text-[var(--text-primary)] text-[12px] font-medium px-2.5 py-1.5 transition cursor-pointer"
              >
                <FolderOpen className="w-3.5 h-3.5 text-[var(--text-secondary)]" />
                {zh ? "打开目录" : "Open Folder"}
              </button>
            }
          />

          <SettingsRow
            icon={<RotateCcw className="w-4 h-4" />}
            title={zh ? "恢复默认设置" : "Reset Settings"}
            description={
              zh
                ? "还原键位、手势、滚轮、切屏与剪贴板等偏好，保留本机身份与已配对设备。"
                : "Restore keymaps, gestures, scroll, crossing, and clipboard preferences while keeping paired devices."
            }
            right={
              <button
                type="button"
                disabled={maintenanceBusy}
                onClick={() => setConfirmAction("reset-settings")}
                className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] disabled:opacity-50 text-[var(--text-primary)] text-[12px] font-medium px-2.5 py-1.5 transition cursor-pointer"
              >
                {zh ? "恢复默认设置" : "Reset Settings"}
              </button>
            }
          />

          <SettingsRow
            icon={<AlertTriangle className="w-4 h-4 text-[var(--amber)]" />}
            title={zh ? "重置本机数据" : "Reset Local Data"}
            description={
              zh
                ? "清理本机配置、密钥身份、已配对记录与缓存，生成全新设备 ID 并重启。"
                : "Clear config, identity keys, paired devices, and caches, then reinitialize with a fresh device ID."
            }
            right={
              <button
                type="button"
                disabled={maintenanceBusy}
                onClick={() => setConfirmAction("reset-data")}
                className="inline-flex items-center gap-1.5 rounded-lg bg-[var(--amber-soft)] text-[var(--amber)] hover:opacity-85 disabled:opacity-50 text-[12px] font-medium px-2.5 py-1.5 transition cursor-pointer"
              >
                {zh ? "重置本机数据" : "Reset Local Data"}
              </button>
            }
          />

          <SettingsRow
            icon={<Trash2 className="w-4 h-4 text-[var(--red)]" />}
            title={zh ? "清理数据并卸载" : "Clear Data & Uninstall"}
            description={
              zh
                ? "清理本机全部数据、开机自启与网络规则，移除应用程序并退出。"
                : "Remove all local data, startup tasks, and firewall rules, then uninstall Rimless and quit."
            }
            right={
              <button
                type="button"
                disabled={maintenanceBusy}
                onClick={() => setConfirmAction("uninstall")}
                className="inline-flex items-center gap-1.5 rounded-lg bg-[var(--red-soft)] text-[var(--red)] hover:opacity-85 disabled:opacity-50 text-[12px] font-medium px-2.5 py-1.5 transition cursor-pointer"
              >
                <Trash2 className="w-3.5 h-3.5" />
                {zh ? "清理并卸载" : "Clear & Uninstall"}
              </button>
            }
          />
        </SettingsGroup>
      </div>

      {confirmAction && (() => {
        const dialog = confirmDialogCopy(confirmAction);
        const accentIcon =
          dialog.tone === "danger" ? (
            <div className="w-9 h-9 rounded-full bg-[var(--red-soft)] text-[var(--red)] flex items-center justify-center shrink-0">
              <Trash2 className="w-4 h-4" />
            </div>
          ) : dialog.tone === "amber" ? (
            <div className="w-9 h-9 rounded-full bg-[var(--amber-soft)] text-[var(--amber)] flex items-center justify-center shrink-0">
              <AlertTriangle className="w-4 h-4" />
            </div>
          ) : (
            <div className="w-9 h-9 rounded-full bg-[var(--bg-input)] text-[var(--text-primary)] flex items-center justify-center shrink-0">
              <RotateCcw className="w-4 h-4" />
            </div>
          );

        const confirmBtnClass =
          dialog.tone === "danger"
            ? "bg-[var(--red)] hover:opacity-90 text-white"
            : dialog.tone === "amber"
            ? "bg-[var(--amber)] hover:opacity-90 text-white"
            : "bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white";

        return (
          <div
            className="fixed inset-0 z-50 flex items-center justify-center bg-black/40 backdrop-blur-[2px] px-4"
            role="dialog"
            aria-modal="true"
            onClick={() => {
              if (!maintenanceBusy) setConfirmAction(null);
            }}
          >
            <div
              className="w-full max-w-[460px] rounded-2xl border border-[var(--border-strong)] bg-[var(--bg-card)] p-5 shadow-2xl space-y-4"
              onClick={(e) => e.stopPropagation()}
            >
              <div className="flex items-start gap-3">
                {accentIcon}
                <div className="min-w-0 space-y-1">
                  <h3 className="text-[14.5px] font-semibold text-[var(--text-primary)] leading-snug">
                    {dialog.title}
                  </h3>
                  <p className="text-[12.5px] text-[var(--text-secondary)] leading-relaxed">
                    {dialog.summary}
                  </p>
                </div>
              </div>

              <ul className="rounded-xl bg-[var(--bg-input)]/70 border border-[var(--border-hairline)] px-3.5 py-3 space-y-2 text-[12px] text-[var(--text-secondary)] leading-relaxed">
                {dialog.impacts.map((line, idx) => (
                  <li key={idx} className="flex items-start gap-2">
                    <span className="mt-1.5 w-1.5 h-1.5 rounded-full bg-[var(--text-tertiary)] shrink-0" />
                    <span>{line}</span>
                  </li>
                ))}
              </ul>

              <div className="flex items-center justify-end gap-2 pt-1">
                <button
                  type="button"
                  disabled={maintenanceBusy}
                  onClick={() => setConfirmAction(null)}
                  className="rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] disabled:opacity-50 text-[var(--text-primary)] text-[12.5px] font-medium px-3.5 py-1.5 transition cursor-pointer"
                >
                  {zh ? "取消" : "Cancel"}
                </button>
                <button
                  type="button"
                  disabled={maintenanceBusy}
                  onClick={() => void handleConfirmMaintenance()}
                  className={`rounded-lg disabled:opacity-50 text-[12.5px] font-medium px-3.5 py-1.5 transition cursor-pointer ${confirmBtnClass}`}
                >
                  {maintenanceBusy
                    ? zh
                      ? "处理中…"
                      : "Working…"
                    : dialog.confirmLabel}
                </button>
              </div>
            </div>
          </div>
        );
      })()}
    </div>
  );
};
