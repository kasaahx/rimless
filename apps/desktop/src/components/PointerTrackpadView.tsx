import React, { useState } from "react";
import { ChevronDown, ChevronRight, MousePointer2 } from "lucide-react";
import { DEFAULT_GESTURE_RULES, DEFAULT_SCROLL_PROFILE, type SafetyPatch } from "../api";
import { COPY, type Locale } from "../i18n";
import type {
  DaemonStatusSnapshot,
  GestureMode,
  GestureRuleConfig,
  PeerInputOverride,
  ScrollProfile,
} from "../types";
import {
  AppleSegmented,
  AppleSwitch,
  DebouncedSlider,
  PageHeader,
  SettingsGroup,
  SettingsRow,
} from "./AppleControls";
import { GestureRulesEditor } from "./GestureRulesEditor";
import {
  collectScopeDevices,
  hasPointerOverride,
  pruneEmptyOverride,
  ScopeBar,
} from "./ScopeBar";
import { ScrollProfilesSection } from "./ScrollProfilesSection";

interface PointerTrackpadViewProps {
  locale: Locale;
  snapshot: DaemonStatusSnapshot;
  scope: string;
  onScopeChange: (next: string) => void;
  highlightId: string | null;
  onUpdateScroll: (mouseWheel: ScrollProfile, trackpad: ScrollProfile) => void;
  onGestureModeChange: (mode: GestureMode) => void;
  onUpdateGestureRules: (next: GestureRuleConfig) => void;
  onUpdateSafety: (opts: SafetyPatch) => void;
  onSetPeerInputOverride: (hostId: string, override: PeerInputOverride | null) => void;
}

export const PointerTrackpadView: React.FC<PointerTrackpadViewProps> = ({
  locale,
  snapshot,
  scope,
  onScopeChange,
  highlightId,
  onUpdateScroll,
  onGestureModeChange,
  onUpdateGestureRules,
  onUpdateSafety,
  onSetPeerInputOverride,
}) => {
  const t = COPY[locale];
  const zh = locale === "zh";
  const isMac = snapshot.os === "MacOS";
  const [gestureMapOpen, setGestureMapOpen] = useState(false);
  const [pointerSpeedPreview, setPointerSpeedPreview] = useState<number | null>(null);

  const devices = collectScopeDevices(snapshot);
  const effectiveScope =
    scope !== "global" && devices.some((d) => d.host_id === scope) ? scope : "global";
  const isGlobal = effectiveScope === "global";

  const overrides = snapshot.peer_overrides ?? {};
  const peerOverride = isGlobal ? null : overrides[effectiveScope] ?? null;
  const isCustomized = !isGlobal && hasPointerOverride(peerOverride);

  const globalPointerSpeed = snapshot.pointer_speed ?? 1.0;
  const globalMouse = snapshot.mouse_wheel_scroll ?? DEFAULT_SCROLL_PROFILE;
  const globalTrackpad = snapshot.trackpad_scroll ?? DEFAULT_SCROLL_PROFILE;
  const globalGestureMode = snapshot.gesture_mode;
  const globalGestureRules = snapshot.gesture_rules ?? DEFAULT_GESTURE_RULES;

  const activePointerSpeed = isCustomized
    ? peerOverride?.pointer_speed ?? globalPointerSpeed
    : globalPointerSpeed;
  const activeMouse = isCustomized
    ? peerOverride?.mouse_wheel_scroll ?? globalMouse
    : globalMouse;
  const activeTrackpad = isCustomized
    ? peerOverride?.trackpad_scroll ?? globalTrackpad
    : globalTrackpad;
  const activeGestureMode = isCustomized
    ? peerOverride?.gesture_mode ?? globalGestureMode
    : globalGestureMode;
  const activeGestureRules = isCustomized
    ? peerOverride?.gesture_rules ?? globalGestureRules
    : globalGestureRules;

  const patchPeerPointer = (patch: Partial<PeerInputOverride>) => {
    if (isGlobal) return;
    const base: PeerInputOverride = {
      ...(peerOverride ?? {}),
      pointer_speed: peerOverride?.pointer_speed ?? globalPointerSpeed,
      mouse_wheel_scroll: peerOverride?.mouse_wheel_scroll ?? { ...globalMouse },
      trackpad_scroll: peerOverride?.trackpad_scroll ?? { ...globalTrackpad },
      gesture_mode: peerOverride?.gesture_mode ?? globalGestureMode,
      gesture_rules: peerOverride?.gesture_rules ?? {
        mappings: { ...globalGestureRules.mappings },
      },
      ...patch,
    };
    onSetPeerInputOverride(effectiveScope, base);
  };

  const commitPointerSpeed = (nextSpeed: number) => {
    const rounded = Math.round(nextSpeed * 100) / 100;
    if (isGlobal) {
      onUpdateSafety({ pointerSpeed: rounded });
    } else if (!disabledPeerEdit) {
      patchPeerPointer({ pointer_speed: rounded });
    }
  };

  const resetPeerPointer = () => {
    if (isGlobal || !peerOverride) return;
    const next: PeerInputOverride = {
      ...(peerOverride.key_rules ? { key_rules: peerOverride.key_rules } : {}),
    };
    onSetPeerInputOverride(effectiveScope, pruneEmptyOverride(next));
  };

  const customGestureCount = Object.values(activeGestureRules.mappings ?? {}).filter(
    (a) => a && a.kind !== "default"
  ).length;

  const hl = (id: string) => (highlightId === id ? "setting-highlight" : "");
  const disabledPeerEdit = !isGlobal && !isCustomized;

  return (
    <div className="max-w-[760px] mx-auto space-y-5 pb-8">
      <PageHeader title={t.pointer.title} subtitle={t.pointer.subtitle} />

      <ScopeBar
        locale={locale}
        devices={devices}
        scope={effectiveScope}
        onScopeChange={onScopeChange}
        hasOverrideFor={(id) => hasPointerOverride(overrides[id])}
        isCustomized={isCustomized}
        onEnableCustom={() => patchPeerPointer({})}
        onResetToGlobal={resetPeerPointer}
      />

      {/* 1. Pointer Movement Speed (Global or Per-Device) */}
      <div id="setting-pointer-speed" className={hl("setting-pointer-speed")}>
        <SettingsGroup title={t.pointer.movementTitle}>
          <div className={disabledPeerEdit ? "opacity-55 pointer-events-none" : ""}>
            <div className="px-4 py-3 space-y-2.5">
              <div className="flex items-start justify-between gap-4">
                <div className="min-w-0">
                  <div className="flex items-center gap-2 text-[13px] font-medium text-[var(--text-primary)]">
                    <MousePointer2 className="w-4 h-4 text-[var(--text-secondary)]" />
                    {t.pointer.pointerSpeedLabel}
                  </div>
                  <div className="text-[11.5px] text-[var(--text-secondary)] mt-0.5 leading-snug">
                    {isGlobal
                      ? t.pointer.pointerSpeedDescGlobal
                      : t.pointer.pointerSpeedDescDevice}
                  </div>
                </div>
                {Math.abs((pointerSpeedPreview ?? activePointerSpeed) - 1.0) > 0.005 && (
                  <button
                    type="button"
                    onClick={() => {
                      setPointerSpeedPreview(null);
                      commitPointerSpeed(1.0);
                    }}
                    className="shrink-0 rounded-md border border-[var(--border-hairline)] bg-[var(--bg-card-subtle)] hover:bg-[var(--bg-input)] px-2 py-0.5 text-[11px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] transition cursor-pointer"
                  >
                    {t.pointer.pointerSpeedReset}
                  </button>
                )}
              </div>
              <div className="flex items-center gap-3">
                <span className="text-[11.5px] text-[var(--text-secondary)] w-12">
                  {t.keyboard.scrollSpeed}
                </span>
                <DebouncedSlider
                  key={`${effectiveScope}:${isCustomized}-pointer-speed`}
                  min={0.25}
                  max={3.0}
                  step={0.05}
                  value={activePointerSpeed}
                  cancelToken={`${effectiveScope}:${isCustomized}`}
                  flushOnUnmount={false}
                  onDraftChange={setPointerSpeedPreview}
                  onCommit={commitPointerSpeed}
                  className="apple-slider flex-1"
                />
                <span className="text-[11.5px] font-mono text-[var(--text-secondary)] w-11 text-right">
                  {(pointerSpeedPreview ?? activePointerSpeed).toFixed(2)}×
                </span>
              </div>
            </div>
          </div>
        </SettingsGroup>
      </div>

      {/* 2. Scroll & Trackpad Gestures (Global or Per-Device) */}
      <div id="setting-scroll" className={hl("setting-scroll")}>
        <SettingsGroup title={t.keyboard.scrollTitle}>
          <div className={disabledPeerEdit ? "opacity-55 pointer-events-none" : ""}>
            <ScrollProfilesSection
              locale={locale}
              mouseWheel={activeMouse}
              trackpad={activeTrackpad}
              cancelToken={`${effectiveScope}:${isCustomized}`}
              flushOnUnmount={false}
              onChange={(mouse_wheel_scroll, trackpad_scroll) =>
                isGlobal
                  ? onUpdateScroll(mouse_wheel_scroll, trackpad_scroll)
                  : !disabledPeerEdit && patchPeerPointer({ mouse_wheel_scroll, trackpad_scroll })
              }
            />
          </div>

          {isMac && (
            <div id="setting-gestures" className={hl("setting-gestures")}>
              <div className={disabledPeerEdit ? "opacity-55 pointer-events-none" : ""}>
                <SettingsRow
                  title={t.keyboard.gesturesLabel}
                  description={t.keyboard.gesturesDesc}
                  right={
                    <AppleSegmented<GestureMode>
                      size="sm"
                      value={activeGestureMode}
                      onChange={(mode) =>
                        isGlobal
                          ? onGestureModeChange(mode)
                          : !disabledPeerEdit && patchPeerPointer({ gesture_mode: mode })
                      }
                      options={[
                        { value: "off", label: t.keyboard.gestureOff },
                        { value: "shortcut", label: t.keyboard.gestureShortcut },
                        { value: "continuous", label: t.keyboard.gestureDock },
                      ]}
                    />
                  }
                />
              </div>
              {activeGestureMode !== "off" && (
                <div className="border-t border-[var(--border-hairline)]">
                  <button
                    type="button"
                    onClick={() => setGestureMapOpen((v) => !v)}
                    className="w-full flex items-center justify-between px-4 py-2 text-left text-[12px] text-[var(--text-secondary)] hover:bg-[var(--bg-card-subtle)] cursor-pointer transition"
                  >
                    <span className="flex items-center gap-2 font-medium">
                      <span>
                        {isGlobal
                          ? t.keyboard.gestureCustomTitle
                          : zh
                          ? "离散手势映射（当前设备）"
                          : "Discrete Gesture Mapping (This Device)"}
                      </span>
                      {customGestureCount > 0 && (
                        <span className="text-[10.5px] px-1.5 py-0.2 rounded bg-[var(--accent-soft)] text-[var(--accent)]">
                          {customGestureCount}
                        </span>
                      )}
                    </span>
                    {gestureMapOpen ? (
                      <ChevronDown className="w-3.5 h-3.5" />
                    ) : (
                      <ChevronRight className="w-3.5 h-3.5" />
                    )}
                  </button>
                  {gestureMapOpen && (
                    <div
                      className={`bg-[var(--bg-card-subtle)] border-t border-[var(--border-hairline)] ${
                        disabledPeerEdit ? "opacity-55 pointer-events-none" : ""
                      }`}
                    >
                      <GestureRulesEditor
                        key={`${effectiveScope}:${isCustomized}`}
                        locale={locale}
                        localOs={snapshot.os}
                        rules={activeGestureRules}
                        onChange={(next) =>
                          isGlobal
                            ? onUpdateGestureRules(next)
                            : !disabledPeerEdit && patchPeerPointer({ gesture_rules: next })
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

      {/* 2. Local Pointer Ergonomics (Global Only) */}
      {isGlobal && (
        <div id="setting-pointer-ergo" className={hl("setting-pointer-ergo")}>
          <SettingsGroup title={t.pointer.ergonomicsTitle}>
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
          </SettingsGroup>
        </div>
      )}
    </div>
  );
};
