import React, { useState } from "react";
import {
  Check,
  ClipboardCopy,
  Command,
  FolderOpen,
  Gamepad2,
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
  DebouncedSlider,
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

type CrossingTriggerMode = "push" | "modifier";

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

  const [maxMbPreview, setMaxMbPreview] = useState<number | null>(null);
  const [pickingDir, setPickingDir] = useState(false);

  const crossingMod: CrossingModifier = snapshot.crossing_modifier ?? "none";
  const triggerMode: CrossingTriggerMode = crossingMod !== "none" ? "modifier" : "push";

  const selectTriggerMode = (mode: CrossingTriggerMode) => {
    if (mode === "push") {
      onUpdateSafety({ crossingModifier: "none" });
    } else {
      onUpdateSafety({
        crossingModifier: crossingMod !== "none" ? crossingMod : "alt",
      });
    }
  };

  const edgePushPx = Math.round(snapshot.edge_push_px ?? 120);
  const edgePushBucket: "0" | "120" | "300" =
    edgePushPx <= 0 ? "0" : edgePushPx <= 210 ? "120" : "300";

  const deadCornerMm = Math.round(snapshot.dead_corner_mm ?? 8);
  const deadCornerBucket =
    deadCornerMm <= 0 ? "0" : deadCornerMm <= 4 ? "4" : deadCornerMm <= 12 ? "8" : "20";

  const clipboardMode: ClipboardMode = snapshot.clipboard_mode ?? "bidirectional";

  const autoFilePeerCount = (snapshot.auto_file_peers ?? []).length;
  const displayedMaxMb = maxMbPreview ?? (snapshot.clipboard_max_mb ?? 16);

  const hl = (id: string) => (highlightId === id ? "setting-highlight" : "");

  return (
    <div className="max-w-[760px] mx-auto space-y-5 pb-8">
      <PageHeader title={t.crossing.title} subtitle={t.crossing.subtitle} />

      {/* 1. 2-Way Mutually Exclusive Crossing Trigger (Edge Push / Hold Modifier) */}
      <section id="setting-trigger" className={`space-y-2 ${hl("setting-trigger")}`}>
        <h3 className="text-[12px] font-semibold text-[var(--text-secondary)] px-0.5">
          {t.crossing.triggerTitle}
        </h3>

        <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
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
                id: "modifier" as const,
                icon: <Command className="w-3.5 h-3.5" />,
                title: zh ? "按住修饰键" : "Hold Modifier",
                badge: null,
                desc: zh
                  ? "按住指定修饰键划过边缘才切换，松开时锁定在当前屏幕。"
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
            <SettingsRow
              title={t.crossing.edgePushLabel}
              description={t.crossing.edgePushDesc}
              right={
                <AppleSegmented<"0" | "120" | "300">
                  size="sm"
                  value={edgePushBucket}
                  onChange={(v) => onUpdateSafety({ edgePushPx: Number(v) })}
                  options={[
                    { value: "0", label: t.crossing.edgeInstant },
                    { value: "120", label: t.crossing.edgeRecommended },
                    { value: "300", label: t.crossing.edgeFirm },
                  ]}
                />
              }
            />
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
                onChange={(mode) => onUpdateSafety({ clipboardMode: mode })}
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
              <DebouncedSlider
                min={1}
                max={64}
                step={1}
                value={snapshot.clipboard_max_mb ?? 16}
                onDraftChange={setMaxMbPreview}
                onCommit={(v) => onUpdateSafety({ clipboardMaxMb: v })}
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
