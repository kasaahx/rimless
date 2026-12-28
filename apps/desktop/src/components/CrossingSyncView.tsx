import React from "react";
import {
  Check,
  ClipboardCopy,
  Gamepad2,
  Lock,
  MousePointerClick,
  Shield,
  Timer,
  Zap,
} from "lucide-react";
import { COPY, type Locale } from "../i18n";
import type { SafetyPatch } from "../api";
import type { ClipboardMode, DaemonStatusSnapshot } from "../types";
import { AppleSegmented, AppleSwitch, SettingsGroup, SettingsRow } from "./AppleControls";

interface CrossingSyncViewProps {
  locale: Locale;
  snapshot: DaemonStatusSnapshot;
  highlightId: string | null;
  onUpdateSafety: (opts: SafetyPatch) => void;
  onToggleLock: () => void;
  onSetFileSharing: (hostId: string | null, enabled: boolean) => void;
  onSetIncomingFileSharing: (hostId: string, enabled: boolean) => void;
}

type CrossingTriggerMode = "push" | "delay" | "double-tap";

export const CrossingSyncView: React.FC<CrossingSyncViewProps> = ({
  locale,
  snapshot,
  highlightId,
  onUpdateSafety,
  onToggleLock,
  onSetFileSharing,
  onSetIncomingFileSharing,
}) => {
  const t = COPY[locale];
  const approved = new Set(snapshot.auto_file_peers);
  const incomingApproved = new Set(snapshot.auto_accept_file_peers);
  const filePeers = new Map(snapshot.peers.map((peer) => [peer.host_id, peer.host_name]));
  for (const peer of snapshot.known_peers ?? []) {
    if (peer.trusted && !filePeers.has(peer.host_id)) {
      filePeers.set(peer.host_id, peer.host_name);
    }
  }
  for (const id of [...approved, ...incomingApproved]) {
    if (!filePeers.has(id)) filePeers.set(id, locale === "zh" ? "离线设备" : "Offline device");
  }

  const triggerMode: CrossingTriggerMode = snapshot.double_tap_to_switch
    ? "double-tap"
    : (snapshot.switch_delay_ms ?? 0) > 0
    ? "delay"
    : "push";

  const selectTriggerMode = (mode: CrossingTriggerMode) => {
    if (mode === "push") {
      onUpdateSafety({
        doubleTapToSwitch: false,
        switchDelayMs: 0,
      });
    } else if (mode === "delay") {
      onUpdateSafety({
        doubleTapToSwitch: false,
        switchDelayMs: (snapshot.switch_delay_ms ?? 0) > 0 ? snapshot.switch_delay_ms : 200,
      });
    } else {
      onUpdateSafety({
        doubleTapToSwitch: true,
        switchDelayMs: 0,
      });
    }
  };

  const deadCornerMm = Math.round(snapshot.dead_corner_mm ?? 8);
  const deadCornerBucket =
    deadCornerMm <= 0 ? "0" : deadCornerMm <= 4 ? "4" : deadCornerMm <= 12 ? "8" : "20";

  const clipboardMode: ClipboardMode =
    snapshot.clipboard_mode ?? (snapshot.clipboard_enabled === false ? "off" : "bidirectional");
  const clipboardModeDesc =
    clipboardMode === "off"
      ? t.crossing.clipboardDescOff
      : clipboardMode === "send-only"
      ? t.crossing.clipboardDescSendOnly
      : clipboardMode === "receive-only"
      ? t.crossing.clipboardDescReceiveOnly
      : t.crossing.clipboardDescBidirectional;

  const hl = (id: string) => (highlightId === id ? "setting-highlight" : "");

  return (
    <div className="max-w-[760px] mx-auto space-y-6 pb-8">
      <div>
        <h1 className="text-[22px] font-semibold tracking-tight text-[var(--text-primary)]">
          {t.crossing.title}
        </h1>
        <p className="text-[13px] text-[var(--text-secondary)] mt-0.5">{t.crossing.subtitle}</p>
      </div>

      {/* 1. Intuitive 3-Way Crossing Trigger Selector */}
      <section id="setting-trigger" className={`space-y-2.5 ${hl("setting-trigger")}`}>
        <div className="px-1">
          <h3 className="text-[13px] font-semibold text-[var(--text-primary)]">
            {t.crossing.triggerTitle}
          </h3>
          <p className="text-[12px] text-[var(--text-secondary)] mt-0.5">
            {t.crossing.triggerSubtitle}
          </p>
        </div>

        <div className="grid grid-cols-1 sm:grid-cols-3 gap-3">
          {(
            [
              {
                id: "push" as const,
                icon: <Zap className="w-4 h-4" />,
                title: t.crossing.modePushTitle,
                badge: t.crossing.modePushBadge,
                desc: t.crossing.modePushDesc,
              },
              {
                id: "delay" as const,
                icon: <Timer className="w-4 h-4" />,
                title: t.crossing.modeDelayTitle,
                badge: null,
                desc: t.crossing.modeDelayDesc,
              },
              {
                id: "double-tap" as const,
                icon: <MousePointerClick className="w-4 h-4" />,
                title: t.crossing.modeDoubleTapTitle,
                badge: null,
                desc: t.crossing.modeDoubleTapDesc,
              },
            ] as const
          ).map((card) => {
            const active = triggerMode === card.id;
            return (
              <button
                key={card.id}
                type="button"
                onClick={() => selectTriggerMode(card.id)}
                className={`text-left rounded-xl border p-3.5 transition cursor-pointer bg-[var(--bg-card)] flex flex-col justify-between ${
                  active
                    ? "border-[var(--accent)] ring-2 ring-[var(--accent-soft)]"
                    : "border-[var(--border-hairline)] hover:border-[var(--border-strong)]"
                }`}
                style={{ boxShadow: "var(--shadow-card)" }}
              >
                <div>
                  <div className="flex items-center justify-between gap-2">
                    <div className="flex items-center gap-1.5 text-[var(--accent)]">
                      {card.icon}
                      <span className="text-[13.5px] font-semibold text-[var(--text-primary)]">
                        {card.title}
                      </span>
                    </div>
                    {active && (
                      <span className="w-5 h-5 rounded-full bg-[var(--accent)] text-white flex items-center justify-center shrink-0">
                        <Check className="w-3 h-3" />
                      </span>
                    )}
                  </div>
                  {card.badge && (
                    <span className="inline-block mt-1 text-[10px] font-semibold px-1.5 py-0.5 rounded-full bg-[var(--accent-soft)] text-[var(--accent)]">
                      {card.badge}
                    </span>
                  )}
                  <p className="text-[12px] text-[var(--text-secondary)] mt-2 leading-relaxed">
                    {card.desc}
                  </p>
                </div>
              </button>
            );
          })}
        </div>

        {/* Contextual fine-tuning directly underneath the selected mode */}
        {triggerMode === "push" && (
          <SettingsGroup>
            <div className="px-4 py-3.5 space-y-2.5">
              <div className="flex items-center justify-between gap-3">
                <div>
                  <div className="text-[13px] font-medium text-[var(--text-primary)]">
                    {t.crossing.edgePushLabel}
                  </div>
                  <div className="text-[12px] text-[var(--text-secondary)]">
                    {t.crossing.edgePushDesc}
                  </div>
                </div>
                <span className="font-mono text-[12px] font-medium text-[var(--accent)] shrink-0">
                  {Math.round(snapshot.edge_push_px)} px
                </span>
              </div>
              <div className="flex flex-wrap items-center gap-3">
                <input
                  type="range"
                  min={0}
                  max={24}
                  step={1}
                  value={Math.round(snapshot.edge_push_px)}
                  onChange={(e) => onUpdateSafety({ edgePushPx: Number(e.target.value) })}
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
          </SettingsGroup>
        )}

        {triggerMode === "delay" && (
          <SettingsGroup>
            <SettingsRow
              title={t.crossing.switchDelayLabel}
              description={t.crossing.switchDelayDesc}
              right={
                <AppleSegmented<string>
                  value={String(snapshot.switch_delay_ms ?? 200)}
                  onChange={(v) => onUpdateSafety({ switchDelayMs: Number(v) })}
                  options={[
                    { value: "150", label: "150 ms" },
                    { value: "200", label: "200 ms" },
                    { value: "300", label: "300 ms" },
                    { value: "500", label: "500 ms" },
                  ]}
                />
              }
            />
          </SettingsGroup>
        )}
      </section>

      {/* 2. Accidental-Switch Protection & Pointer Feel */}
      <div id="setting-protection" className={hl("setting-protection")}>
        <SettingsGroup title={t.crossing.protectionTitle}>
          <div id="setting-game-mode" className={hl("setting-game-mode")}>
            <SettingsRow
              icon={<Gamepad2 className="w-4 h-4 text-[var(--accent)]" />}
              title={
                <div className="flex items-center gap-2">
                  <span>{t.crossing.gameModeLabel}</span>
                  {snapshot.prevent_fullscreen_crossing && snapshot.fullscreen_active && (
                    <span className="text-[11px] font-medium px-2 py-0.5 rounded-full bg-[var(--amber-soft)] text-[var(--amber)]">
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
              icon={<Shield className="w-4 h-4 text-[var(--accent)]" />}
              title={t.crossing.deadCornerLabel}
              description={t.crossing.deadCornerDesc}
              right={
                <AppleSegmented<string>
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

          <div id="setting-cursor-lock" className={hl("setting-cursor-lock")}>
            <SettingsRow
              icon={<Lock className="w-4 h-4 text-[var(--accent)]" />}
              title={t.crossing.cursorLockLabel}
              description={t.crossing.cursorLockDesc}
              right={<AppleSwitch checked={snapshot.cursor_locked} onChange={onToggleLock} />}
            />
          </div>
        </SettingsGroup>
      </div>

      {/* 3. Clipboard & Device Sync */}
      <div id="setting-clipboard" className={hl("setting-clipboard")}>
        <SettingsGroup title={t.crossing.syncTitle}>
          <SettingsRow
            icon={<ClipboardCopy className="w-4 h-4 text-[var(--accent)]" />}
            title={t.crossing.clipboardEnabledLabel}
            description={clipboardModeDesc}
            right={
              <AppleSegmented<ClipboardMode>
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

          <SettingsRow
            title={locale === "zh" ? "自动发送复制的文件" : "Automatically send copied files"}
            description={locale === "zh"
              ? "只发送给下方授权的电脑。关闭后仍可在设备页手动发送。"
              : "Only to computers you allow below. Manual sending remains available in Devices."}
            right={<AppleSwitch checked={!!snapshot.auto_send_files} onChange={(v) => onSetFileSharing(null, v)} />}
          />
          {snapshot.auto_send_files && filePeers.size === 0 && (
            <p className="px-4 py-3 text-[12px] text-[var(--text-secondary)]">
              {locale === "zh" ? "请先连接电脑，再选择接收设备。" : "Connect a computer to choose a recipient."}
            </p>
          )}
          {snapshot.auto_send_files && [...filePeers].map(([id, name]) => (
            <SettingsRow
              key={id}
              title={name}
              description={id}
              right={<AppleSwitch checked={approved.has(id)} onChange={(v) => onSetFileSharing(id, v)} />}
            />
          ))}
          <SettingsRow
            title={locale === "zh" ? "自动接收对方发来的文件" : "Automatically accept incoming files"}
            description={locale === "zh"
              ? "默认关闭。打开后，下方授权的电脑发来的文件会直接写入下载目录。"
              : "Off by default. When enabled, files from the computers you allow below are saved without a prompt."}
          />
          {[...filePeers].map(([id, name]) => (
            <SettingsRow
              key={`incoming-${id}`}
              title={name}
              description={id}
              right={<AppleSwitch checked={incomingApproved.has(id)} onChange={(v) => onSetIncomingFileSharing(id, v)} />}
            />
          ))}

          {(clipboardMode !== "off" || snapshot.auto_send_files) && (
            <div className="px-4 py-3.5 space-y-2 bg-[var(--bg-card-subtle)]">
              <div className="flex items-center justify-between gap-3">
                <div>
                  <div className="text-[13px] font-medium text-[var(--text-primary)]">
                    {t.crossing.clipboardMaxMbLabel}
                  </div>
                  <div className="text-[12px] text-[var(--text-secondary)]">
                    {t.crossing.clipboardMaxMbDesc}
                  </div>
                </div>
                <span className="font-mono text-[12px] font-medium text-[var(--accent)] shrink-0">
                  {snapshot.clipboard_max_mb ?? 16} MB
                </span>
              </div>
              <input
                type="range"
                min={1}
                max={64}
                step={1}
                value={snapshot.clipboard_max_mb ?? 16}
                onChange={(e) => onUpdateSafety({ clipboardMaxMb: Number(e.target.value) })}
                className="apple-slider w-full"
              />
            </div>
          )}

          <div id="setting-screen-lock" className={hl("setting-screen-lock")}>
            <SettingsRow
              title={t.crossing.syncScreenLockLabel}
              description={t.crossing.syncScreenLockDesc}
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
            description={t.crossing.syncLockKeysDesc}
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
