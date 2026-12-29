import React, { useEffect, useRef, useState } from "react";
import {
  Check,
  ClipboardCopy,
  Command,
  FolderOpen,
  Gamepad2,
  MousePointerClick,
  RotateCcw,
  Shield,
  Zap,
} from "lucide-react";
import { COPY, type Locale } from "../i18n";
import type { SafetyPatch } from "../api";
import type { ClipboardMode, CrossingModifier, DaemonStatusSnapshot } from "../types";
import {
  AppleSegmented,
  AppleSwitch,
  PageHeader,
  SettingsGroup,
  SettingsRow,
} from "./AppleControls";

interface CrossingSyncViewProps {
  locale: Locale;
  snapshot: DaemonStatusSnapshot;
  highlightId: string | null;
  onUpdateSafety: (opts: SafetyPatch) => void;
  onPickFileSaveDir: () => void | Promise<void>;
  onResetFileSaveDir: () => void | Promise<void>;
  onGoToDevices?: () => void;
}

type CrossingTriggerMode = "push" | "double-tap" | "modifier";

export const CrossingSyncView: React.FC<CrossingSyncViewProps> = ({
  locale,
  snapshot,
  highlightId,
  onUpdateSafety,
  onPickFileSaveDir,
  onResetFileSaveDir,
  onGoToDevices,
}) => {
  const t = COPY[locale];
  const zh = locale === "zh";

  const [edgePushDraft, setEdgePushDraft] = useState<number | null>(null);
  const [maxMbDraft, setMaxMbDraft] = useState<number | null>(null);
  const [pickingDir, setPickingDir] = useState(false);
  const edgePushTimerRef = useRef<number | null>(null);
  const maxMbTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (edgePushTimerRef.current != null) window.clearTimeout(edgePushTimerRef.current);
      if (maxMbTimerRef.current != null) window.clearTimeout(maxMbTimerRef.current);
    };
  }, []);

  const crossingMod: CrossingModifier = snapshot.crossing_modifier ?? "none";
  const triggerMode: CrossingTriggerMode =
    crossingMod !== "none"
      ? "modifier"
      : snapshot.double_tap_to_switch
      ? "double-tap"
      : "push";

  const selectTriggerMode = (mode: CrossingTriggerMode) => {
    setEdgePushDraft(null);
    if (mode === "push") {
      onUpdateSafety({
        doubleTapToSwitch: false,
        switchDelayMs: 0,
        crossingModifier: "none",
        edgePushPx: snapshot.edge_push_px > 0 ? snapshot.edge_push_px : 6,
      });
    } else if (mode === "double-tap") {
      onUpdateSafety({
        doubleTapToSwitch: true,
        switchDelayMs: 0,
        crossingModifier: "none",
        edgePushPx: 0,
      });
    } else {
      onUpdateSafety({
        doubleTapToSwitch: false,
        switchDelayMs: 0,
        crossingModifier: crossingMod !== "none" ? crossingMod : "alt",
        edgePushPx: 0,
      });
    }
  };

  const deadCornerMm = Math.round(snapshot.dead_corner_mm ?? 8);
  const deadCornerBucket =
    deadCornerMm <= 0 ? "0" : deadCornerMm <= 4 ? "4" : deadCornerMm <= 12 ? "8" : "20";

  const clipboardMode: ClipboardMode =
    snapshot.clipboard_mode ?? (snapshot.clipboard_enabled === false ? "off" : "bidirectional");

  const autoFilePeerCount = (snapshot.auto_file_peers ?? []).length;
  const displayedEdgePush = edgePushDraft ?? Math.round(snapshot.edge_push_px);
  const displayedMaxMb = maxMbDraft ?? (snapshot.clipboard_max_mb ?? 16);

  const commitEdgePush = (valOverride?: number) => {
    if (edgePushTimerRef.current != null) {
      window.clearTimeout(edgePushTimerRef.current);
      edgePushTimerRef.current = null;
    }
    const next = valOverride ?? edgePushDraft;
    if (next != null) {
      // Explicitly zero any legacy `switch_delay_ms` so Edge Push always takes effect.
      onUpdateSafety({ edgePushPx: next, switchDelayMs: 0 });
      setEdgePushDraft(null);
    }
  };

  const commitMaxMb = (valOverride?: number) => {
    if (maxMbTimerRef.current != null) {
      window.clearTimeout(maxMbTimerRef.current);
      maxMbTimerRef.current = null;
    }
    const next = valOverride ?? maxMbDraft;
    if (next != null) {
      onUpdateSafety({ clipboardMaxMb: next });
      setMaxMbDraft(null);
    }
  };

  const hl = (id: string) => (highlightId === id ? "setting-highlight" : "");

  return (
    <div className="max-w-[760px] mx-auto space-y-5 pb-8">
      <PageHeader title={t.crossing.title} subtitle={t.crossing.subtitle} />

      {/* 1. 3-Way Mutually Exclusive Crossing Trigger (Push / Double-Tap / Hold Modifier) */}
      <section id="setting-trigger" className={`space-y-2 ${hl("setting-trigger")}`}>
        <h3 className="text-[12px] font-semibold text-[var(--text-secondary)] px-0.5">
          {t.crossing.triggerTitle}
        </h3>

        <div className="grid grid-cols-1 sm:grid-cols-3 gap-2.5">
          {(
            [
              {
                id: "push" as const,
                icon: <Zap className="w-3.5 h-3.5" />,
                title: t.crossing.modePushTitle,
                badge: t.crossing.modePushBadge,
                desc: t.crossing.modePushDesc,
              },
              {
                id: "double-tap" as const,
                icon: <MousePointerClick className="w-3.5 h-3.5" />,
                title: t.crossing.modeDoubleTapTitle,
                badge: null,
                desc: t.crossing.modeDoubleTapDesc,
              },
              {
                id: "modifier" as const,
                icon: <Command className="w-3.5 h-3.5" />,
                title: zh ? "按住修饰键" : "Hold Modifier",
                badge: null,
                desc: zh
                  ? "按住指定修饰键划过边缘才切换，平时零误触。"
                  : "Hold a chosen modifier key while sliding across edges.",
              },
            ] as const
          ).map((card) => {
            const active = triggerMode === card.id;
            return (
              <button
                key={card.id}
                type="button"
                onClick={() => selectTriggerMode(card.id)}
                className={`text-left rounded-xl border p-3 transition cursor-pointer bg-[var(--bg-card)] ${
                  active
                    ? "border-[var(--accent)] ring-1 ring-[var(--accent)]/25"
                    : "border-[var(--border-hairline)] hover:border-[var(--border-strong)]"
                }`}
              >
                <div className="flex items-center justify-between gap-1.5">
                  <div className="flex items-center gap-1.5 text-[var(--text-primary)] min-w-0">
                    <span
                      className={active ? "text-[var(--accent)]" : "text-[var(--text-secondary)]"}
                    >
                      {card.icon}
                    </span>
                    <span className="text-[12.5px] font-semibold truncate">{card.title}</span>
                    {card.badge && (
                      <span className="text-[10px] font-medium px-1.5 py-0.2 rounded bg-[var(--bg-input)] text-[var(--text-secondary)] shrink-0">
                        {card.badge}
                      </span>
                    )}
                  </div>
                  {active && <Check className="w-3.5 h-3.5 text-[var(--accent)] shrink-0" />}
                </div>
                <p className="text-[11.5px] text-[var(--text-secondary)] mt-1.5 leading-snug">
                  {card.desc}
                </p>
              </button>
            );
          })}
        </div>

        {triggerMode === "push" && (
          <SettingsGroup>
            <div className="px-4 py-3 space-y-2">
              <div className="flex items-center justify-between gap-3">
                <span className="text-[12.5px] font-medium text-[var(--text-primary)]">
                  {t.crossing.edgePushLabel}
                </span>
                <span className="font-mono text-[12px] text-[var(--accent)]">
                  {displayedEdgePush} px
                </span>
              </div>
              <div className="flex flex-wrap items-center gap-3">
                <input
                  type="range"
                  min={0}
                  max={24}
                  step={1}
                  value={displayedEdgePush}
                  onChange={(e) => {
                    const v = Number(e.target.value);
                    setEdgePushDraft(v);
                    if (edgePushTimerRef.current != null) window.clearTimeout(edgePushTimerRef.current);
                    edgePushTimerRef.current = window.setTimeout(() => commitEdgePush(v), 240);
                  }}
                  onPointerUp={() => commitEdgePush()}
                  onKeyUp={() => commitEdgePush()}
                  onBlur={() => commitEdgePush()}
                  className="apple-slider flex-1 min-w-[160px]"
                />
                <div className="flex items-center gap-1">
                  {[
                    { px: 0, label: t.crossing.edgeInstant },
                    { px: 6, label: t.crossing.edgeRecommended },
                    { px: 16, label: t.crossing.edgeFirm },
                  ].map((preset) => (
                    <button
                      key={preset.px}
                      type="button"
                      onClick={() => {
                        if (edgePushTimerRef.current != null) {
                          window.clearTimeout(edgePushTimerRef.current);
                          edgePushTimerRef.current = null;
                        }
                        setEdgePushDraft(null);
                        onUpdateSafety({ edgePushPx: preset.px, switchDelayMs: 0 });
                      }}
                      className={`px-2 py-0.5 rounded-md text-[11px] font-medium transition cursor-pointer ${
                        displayedEdgePush === preset.px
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
          </SettingsGroup>
        )}

        {triggerMode === "modifier" && (
          <SettingsGroup>
            <SettingsRow
              title={zh ? "穿越时需按住的修饰键" : "Required Modifier Key"}
              description={
                zh
                  ? "按住该键并将光标滑过边缘立即切换，松开时锁定在当前屏幕"
                  : "Hold this key while sliding across a shared edge to cross"
              }
              right={
                <AppleSegmented<Exclude<CrossingModifier, "none">>
                  size="sm"
                  value={crossingMod === "none" ? "alt" : crossingMod}
                  onChange={(m) => onUpdateSafety({ crossingModifier: m })}
                  options={[
                    { value: "alt", label: "Alt / ⌥" },
                    { value: "ctrl", label: "Ctrl / ⌃" },
                    { value: "shift", label: "Shift / ⇧" },
                    { value: "super", label: "Cmd / Win" },
                  ]}
                />
              }
            />
          </SettingsGroup>
        )}
      </section>

      {/* 2. Safeguards & Pointer */}
      <div id="setting-protection" className={hl("setting-protection")}>
        <SettingsGroup title={t.crossing.protectionTitle}>
          <div id="setting-game-mode" className={hl("setting-game-mode")}>
            <SettingsRow
              icon={<Gamepad2 className="w-4 h-4" />}
              title={
                <div className="flex items-center gap-2">
                  <span>{t.crossing.gameModeLabel}</span>
                  {snapshot.prevent_fullscreen_crossing && snapshot.fullscreen_active && (
                    <span className="text-[10.5px] font-medium px-1.5 py-0.5 rounded bg-[var(--amber-soft)] text-[var(--amber)]">
                      {t.status.gameModeActive}
                    </span>
                  )}
                </div>
              }
              description={t.crossing.gameModeDesc}
              right={
                <AppleSwitch
                  checked={Boolean(snapshot.prevent_fullscreen_crossing)}
                  onChange={(v) => onUpdateSafety({ preventFullscreenCrossing: v })}
                />
              }
            />
          </div>

          <div id="setting-dead-corner" className={hl("setting-dead-corner")}>
            <SettingsRow
              icon={<Shield className="w-4 h-4" />}
              title={t.crossing.deadCornerLabel}
              description={t.crossing.deadCornerDesc}
              right={
                <AppleSegmented<string>
                  size="sm"
                  value={deadCornerBucket}
                  onChange={(v) => onUpdateSafety({ deadCornerMm: Number(v) })}
                  options={[
                    { value: "0", label: t.crossing.deadCornerOff },
                    { value: "4", label: t.crossing.deadCornerSmall },
                    { value: "8", label: t.crossing.deadCornerMedium },
                    { value: "20", label: t.crossing.deadCornerLarge },
                  ]}
                />
              }
            />
          </div>

          <SettingsRow
            title={t.crossing.shakeLabel}
            description={t.crossing.shakeDesc}
            right={
              <AppleSwitch
                checked={snapshot.shake_to_recall ?? true}
                onChange={(v) => onUpdateSafety({ shakeToRecall: v })}
              />
            }
          />

          <SettingsRow
            title={t.crossing.speedNormLabel}
            description={t.crossing.speedNormDesc}
            right={
              <AppleSwitch
                checked={snapshot.normalize_pointer_speed}
                onChange={(v) => onUpdateSafety({ normalizePointerSpeed: v })}
              />
            }
          />
        </SettingsGroup>
      </div>

      {/* 3. Clipboard, Files & Lock Sync */}
      <div id="setting-clipboard" className={hl("setting-clipboard")}>
        <SettingsGroup title={t.crossing.syncTitle}>
          <SettingsRow
            icon={<ClipboardCopy className="w-4 h-4" />}
            title={t.crossing.clipboardEnabledLabel}
            right={
              <AppleSegmented<ClipboardMode>
                size="sm"
                value={clipboardMode}
                onChange={(mode) =>
                  onUpdateSafety({
                    clipboardMode: mode,
                    clipboardEnabled: mode !== "off",
                  })
                }
                options={[
                  { value: "off", label: t.crossing.clipboardModeOff },
                  { value: "bidirectional", label: t.crossing.clipboardModeBidirectional },
                  { value: "send-only", label: t.crossing.clipboardModeSendOnly },
                  { value: "receive-only", label: t.crossing.clipboardModeReceiveOnly },
                ]}
              />
            }
          />

          {(clipboardMode !== "off" || autoFilePeerCount > 0) && (
            <div className="px-4 py-3 space-y-1.5 bg-[var(--bg-card-subtle)]">
              <div className="flex items-center justify-between gap-3">
                <span className="text-[12.5px] font-medium text-[var(--text-primary)]">
                  {t.crossing.clipboardMaxMbLabel}
                </span>
                <span className="font-mono text-[12px] text-[var(--accent)]">
                  {displayedMaxMb} MiB
                </span>
              </div>
              <input
                type="range"
                min={1}
                max={64}
                step={1}
                value={displayedMaxMb}
                onChange={(e) => {
                  const v = Number(e.target.value);
                  setMaxMbDraft(v);
                  if (maxMbTimerRef.current != null) window.clearTimeout(maxMbTimerRef.current);
                  maxMbTimerRef.current = window.setTimeout(() => commitMaxMb(v), 240);
                }}
                onPointerUp={() => commitMaxMb()}
                onKeyUp={() => commitMaxMb()}
                onBlur={() => commitMaxMb()}
                className="apple-slider w-full"
              />
              <p className="text-[11px] text-[var(--text-tertiary)]">
                {zh
                  ? "控制图片剪贴板与复制文件自动发送的单文件大小上限（手动发送文件上限为 256 MiB）。"
                  : "Applies to clipboard images and auto-sent copied files (manual file send supports up to 256 MiB)."}
              </p>
            </div>
          )}

          <div id="setting-file-save-dir" className={hl("setting-file-save-dir")}>
            <SettingsRow
              icon={<FolderOpen className="w-4 h-4" />}
              title={zh ? "接收文件默认保存目录（全局）" : "Incoming File Save Folder (Global)"}
              description={
                <div className="space-y-0.5">
                  <div className="font-mono text-[11px]">
                    {snapshot.file_save_dir || "~/Downloads/Rimless"}
                  </div>
                  {autoFilePeerCount > 0 && onGoToDevices && (
                    <button
                      type="button"
                      onClick={onGoToDevices}
                      className="text-[11px] text-[var(--accent)] hover:underline cursor-pointer"
                    >
                      {zh
                        ? `已为 ${autoFilePeerCount} 台设备开启自动发文件 · 前往管理`
                        : `Auto-send enabled for ${autoFilePeerCount} device(s) · Manage`}
                    </button>
                  )}
                </div>
              }
              right={
                <div className="flex items-center gap-1.5">
                  {snapshot.file_save_dir_custom && (
                    <button
                      type="button"
                      onClick={onResetFileSaveDir}
                      className="inline-flex items-center gap-1 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[11.5px] font-medium text-[var(--text-secondary)] px-2 py-1 cursor-pointer"
                    >
                      <RotateCcw className="w-3 h-3" />
                      {zh ? "恢复默认" : "Default"}
                    </button>
                  )}
                  <button
                    type="button"
                    disabled={pickingDir}
                    onClick={() => {
                      setPickingDir(true);
                      Promise.resolve(onPickFileSaveDir()).finally(() => setPickingDir(false));
                    }}
                    className="rounded-md border border-[var(--border-strong)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] disabled:opacity-50 text-[11.5px] font-medium text-[var(--text-primary)] px-2.5 py-1 cursor-pointer"
                  >
                    {zh ? "选择目录" : "Choose Folder"}
                  </button>
                </div>
              }
            />
          </div>

          <div id="setting-screen-lock" className={hl("setting-screen-lock")}>
            <SettingsRow
              title={t.crossing.syncScreenLockLabel}
              description={
                zh
                  ? "本机锁屏时通知已连接设备一起锁屏（需两端都开启此开关）。"
                  : "Notify connected devices to lock when this computer locks (must be enabled on both computers)."
              }
              right={
                <AppleSwitch
                  checked={Boolean(snapshot.sync_screen_lock)}
                  onChange={(v) => onUpdateSafety({ syncScreenLock: v })}
                />
              }
            />
          </div>

          <SettingsRow
            title={t.crossing.syncLockKeysLabel}
            description={
              zh
                ? "跨屏时同步 CapsLock 状态（Windows 间同步 NumLock，Mac 跨入 Windows 不会关闭小键盘）。"
                : "Sync CapsLock across hosts (Windows↔Windows also syncs NumLock; Mac→Windows preserves Windows NumLock)."
            }
            right={
              <AppleSwitch
                checked={snapshot.sync_lock_keys ?? true}
                onChange={(v) => onUpdateSafety({ syncLockKeys: v })}
              />
            }
          />
        </SettingsGroup>
      </div>
    </div>
  );
};
