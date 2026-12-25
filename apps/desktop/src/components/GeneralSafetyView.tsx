import React from "react";
import {
  AlertTriangle,
  CheckCircle2,
  Gamepad2,
  Power,
  RefreshCw,
  Shield,
  Sparkles,
  Trash2,
} from "lucide-react";
import { COPY, type Locale } from "../i18n";
import type { DaemonStatusSnapshot, GestureMode, HotkeyBinding, HotkeysConfig } from "../types";
import { AppleSegmented, AppleSwitch, SettingsGroup, SettingsRow } from "./AppleControls";

const SWITCH_PRESETS: { id: string; label: string; binding: HotkeyBinding }[] = [
  { id: "ctrl+alt+Tab", label: "⌃ ⌥ Tab", binding: { ctrl: true, alt: true, shift: false, super_key: false, key: "Tab" } },
  { id: "alt+shift+KeyS", label: "⌥ ⇧ S", binding: { ctrl: false, alt: true, shift: true, super_key: false, key: "KeyS" } },
  { id: "ctrl+shift+Tab", label: "⌃ ⇧ Tab", binding: { ctrl: true, alt: false, shift: true, super_key: false, key: "Tab" } },
  { id: "F12", label: "F12", binding: { ctrl: false, alt: false, shift: false, super_key: false, key: "F12" } },
];

const LOCK_PRESETS: { id: string; label: string; binding: HotkeyBinding }[] = [
  { id: "ctrl+alt+KeyL", label: "⌃ ⌥ L", binding: { ctrl: true, alt: true, shift: false, super_key: false, key: "KeyL" } },
  { id: "ctrl+shift+KeyL", label: "⌃ ⇧ L", binding: { ctrl: true, alt: false, shift: true, super_key: false, key: "KeyL" } },
  { id: "ScrollLock", label: "ScrollLock", binding: { ctrl: false, alt: false, shift: false, super_key: false, key: "ScrollLock" } },
];

function bindingId(b: HotkeyBinding): string {
  const mods: string[] = [];
  if (b.ctrl) mods.push("ctrl");
  if (b.alt) mods.push("alt");
  if (b.shift) mods.push("shift");
  if (b.super_key) mods.push("super");
  mods.push(b.key);
  return mods.join("+");
}

interface GeneralSafetyViewProps {
  locale: Locale;
  snapshot: DaemonStatusSnapshot;
  hotkeys: HotkeysConfig;
  daemonOnline: boolean;
  onUpdateSafety: (opts: {
    edgePushPx?: number | null;
    shakeToRecall?: boolean | null;
    preventFullscreenCrossing?: boolean | null;
    normalizePointerSpeed?: boolean | null;
  }) => void;
  onUpdateHotkeys: (hotkeys: HotkeysConfig) => void;
  onToggleLock: () => void;
  onGestureModeChange: (mode: GestureMode) => void;
  onRequestAccessibility: () => void;
  onOpenInputMonitoring: () => void;
  onStartDaemon: () => void;
  onStopDaemon: () => void;
  onInstallAutostart: () => void;
  onUninstallAutostart: () => void;
}

export const GeneralSafetyView: React.FC<GeneralSafetyViewProps> = ({
  locale,
  snapshot,
  hotkeys,
  daemonOnline,
  onUpdateSafety,
  onUpdateHotkeys,
  onToggleLock,
  onGestureModeChange,
  onRequestAccessibility,
  onOpenInputMonitoring,
  onStartDaemon,
  onStopDaemon,
  onInstallAutostart,
  onUninstallAutostart,
}) => {
  const t = COPY[locale];
  const isMac = snapshot.os === "MacOS";
  const inputMonOk = snapshot.input_monitoring_trusted ?? true;
  const captureOk = snapshot.capture_active ?? true;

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

      {/* Permissions & Capture Engine */}
      <SettingsGroup title={t.general.permissionsTitle}>
        <SettingsRow
          icon={<Shield className="w-4 h-4 text-[var(--accent)]" />}
          title={t.general.axLabel}
          description={t.general.axDesc}
          right={
            <div className="flex items-center gap-2">
              {statusPill(snapshot.accessibility_trusted, t.general.granted, t.general.missing)}
              {isMac && !snapshot.accessibility_trusted && (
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

        {isMac && (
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
        )}

        <SettingsRow
          icon={<Sparkles className="w-4 h-4 text-[var(--accent)]" />}
          title={t.general.captureLabel}
          description={t.general.captureDesc}
          right={statusPill(captureOk, t.general.active, t.general.inactive)}
        />
      </SettingsGroup>

      {/* Crossing Ergonomics & Safety */}
      <SettingsGroup title={t.general.ergonomicsTitle}>
        <SettingsRow
          icon={<Gamepad2 className="w-4 h-4 text-[var(--accent)]" />}
          title={
            <div className="flex items-center gap-2">
              <span>{t.general.gameModeLabel}</span>
              {snapshot.prevent_fullscreen_crossing && snapshot.fullscreen_active && (
                <span className="text-[11px] font-medium px-2 py-0.5 rounded-full bg-[var(--amber-soft)] text-[var(--amber)]">
                  {t.status.gameModeActive}
                </span>
              )}
            </div>
          }
          description={t.general.gameModeDesc}
          right={
            <AppleSwitch
              checked={Boolean(snapshot.prevent_fullscreen_crossing)}
              onChange={(v) => onUpdateSafety({ preventFullscreenCrossing: v })}
            />
          }
        />

        {/* Edge Push Slider */}
        <div className="px-4 py-3.5 space-y-2.5">
          <div className="flex items-center justify-between gap-3">
            <div>
              <div className="text-[13px] font-medium text-[var(--text-primary)]">
                {t.general.edgePushLabel}
              </div>
              <div className="text-[12px] text-[var(--text-secondary)]">
                {t.general.edgePushDesc}
              </div>
            </div>
            <span className="font-mono text-[12px] font-medium text-[var(--accent)] shrink-0">
              {Math.round(snapshot.edge_push_px)} px
            </span>
          </div>
          <div className="flex items-center gap-3">
            <input
              type="range"
              min={0}
              max={24}
              step={1}
              value={Math.round(snapshot.edge_push_px)}
              onChange={(e) => onUpdateSafety({ edgePushPx: Number(e.target.value) })}
              className="apple-slider flex-1"
            />
            <div className="flex items-center gap-1">
              {[
                { px: 0, label: t.general.edgeInstant },
                { px: 6, label: t.general.edgeRecommended },
                { px: 16, label: t.general.edgeFirm },
              ].map((preset) => (
                <button
                  key={preset.px}
                  type="button"
                  onClick={() => onUpdateSafety({ edgePushPx: preset.px })}
                  className={`px-2 py-0.5 rounded-md text-[11px] font-medium transition cursor-pointer ${
                    Math.round(snapshot.edge_push_px) === preset.px
                      ? "bg-[var(--accent)] text-white"
                      : "bg-[var(--bg-input)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                  }`}
                >
                  {preset.label}
                </button>
              ))}
            </div>
          </div>
        </div>

        <SettingsRow
          title={t.general.shakeLabel}
          description={t.general.shakeDesc}
          right={
            <AppleSwitch
              checked={snapshot.shake_to_recall ?? true}
              onChange={(v) => onUpdateSafety({ shakeToRecall: v })}
            />
          }
        />

        <SettingsRow
          title={t.general.speedNormLabel}
          description={t.general.speedNormDesc}
          right={
            <AppleSwitch
              checked={snapshot.normalize_pointer_speed}
              onChange={(v) => onUpdateSafety({ normalizePointerSpeed: v })}
            />
          }
        />

        <SettingsRow
          title={t.general.cursorLockLabel}
          description={t.general.cursorLockDesc}
          right={<AppleSwitch checked={snapshot.cursor_locked} onChange={onToggleLock} />}
        />
      </SettingsGroup>

      {/* macOS Trackpad Multi-Finger Gestures */}
      {isMac && (
        <SettingsGroup title={t.general.gesturesTitle} subtitle={t.general.gesturesDesc}>
          <div className="px-4 py-3 flex items-center justify-between gap-3">
            <span className="text-[13px] font-medium text-[var(--text-primary)]">
              {t.general.gesturesTitle}
            </span>
            <AppleSegmented<GestureMode>
              value={snapshot.gesture_mode}
              onChange={onGestureModeChange}
              options={[
                { value: "off", label: t.general.gestureOff },
                { value: "multitouch", label: t.general.gestureShortcut },
                { value: "multitouch-dock", label: t.general.gestureDock },
              ]}
            />
          </div>
        </SettingsGroup>
      )}

      {/* Startup & Daemon Controls */}
      <SettingsGroup title={t.general.serviceTitle}>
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

      {/* Global Shortcuts (Customizable) */}
      <SettingsGroup title={t.general.shortcutsTitle}>
        <SettingsRow
          title={t.general.scSwitch}
          right={
            <select
              aria-label={t.general.scSwitch}
              value={bindingId(hotkeys.switch_host)}
              onChange={(e) => {
                const chosen = SWITCH_PRESETS.find((p) => p.id === e.target.value);
                if (chosen) {
                  onUpdateHotkeys({ ...hotkeys, switch_host: chosen.binding });
                }
              }}
              className="font-mono text-[12px] px-2.5 py-1 rounded-md bg-[var(--bg-input)] border border-[var(--border-hairline)] text-[var(--text-primary)] cursor-pointer"
            >
              {SWITCH_PRESETS.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.label}
                </option>
              ))}
            </select>
          }
        />
        <SettingsRow
          title={t.general.scLock}
          right={
            <select
              aria-label={t.general.scLock}
              value={bindingId(hotkeys.cursor_lock)}
              onChange={(e) => {
                const chosen = LOCK_PRESETS.find((p) => p.id === e.target.value);
                if (chosen) {
                  onUpdateHotkeys({ ...hotkeys, cursor_lock: chosen.binding });
                }
              }}
              className="font-mono text-[12px] px-2.5 py-1 rounded-md bg-[var(--bg-input)] border border-[var(--border-hairline)] text-[var(--text-primary)] cursor-pointer"
            >
              {LOCK_PRESETS.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.label}
                </option>
              ))}
            </select>
          }
        />
        <SettingsRow
          title={t.general.scEscape}
          right={
            <kbd className="font-mono text-[12px] px-2.5 py-1 rounded-md bg-[var(--bg-input)] border border-[var(--border-hairline)] text-[var(--text-primary)]">
              {t.general.scEscapeKeys}
            </kbd>
          }
        />
      </SettingsGroup>
    </div>
  );
};
