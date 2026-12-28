import React, { useEffect, useState } from "react";
import {
  ArrowRight,
  Check,
  ChevronDown,
  ChevronRight,
  Mouse,
  Radio,
  RotateCcw,
  Sliders,
} from "lucide-react";
import { COPY, type Locale } from "../i18n";
import type {
  ChordRule,
  GestureMode,
  GestureRuleConfig,
  HotkeyBinding,
  HotkeysConfig,
  KeyRuleConfig,
  OsKind,
  ScrollProfile,
} from "../types";
import {
  AppleSegmented,
  AppleSwitch,
  Kbd,
  PageHeader,
  SettingsGroup,
  SettingsRow,
} from "./AppleControls";
import { GestureRulesEditor } from "./GestureRulesEditor";
import { KeymapPanel } from "./KeymapPanel";

interface KeyboardScrollViewProps {
  locale: Locale;
  localOs: OsKind;
  keyRules: KeyRuleConfig;
  mouseWheel: ScrollProfile;
  trackpad: ScrollProfile;
  gestureMode: GestureMode;
  gestureRules: GestureRuleConfig;
  hotkeys: HotkeysConfig;
  highlightId: string | null;
  onUpdateKeyRules: (next: KeyRuleConfig, toastMsg?: string) => void;
  onUpdateScroll: (mouseWheel: ScrollProfile, trackpad: ScrollProfile) => void;
  onGestureModeChange: (mode: GestureMode) => void;
  onUpdateGestureRules: (next: GestureRuleConfig) => void;
  onUpdateHotkeys: (patch: Partial<HotkeysConfig>) => void;
}

function browserCodeToKeyCode(code: string): string {
  if (code === "MetaLeft") return "SuperLeft";
  if (code === "MetaRight") return "SuperRight";
  return code;
}

function formatHotkey(b: HotkeyBinding): string {
  const parts: string[] = [];
  if (b.ctrl) parts.push("⌃");
  if (b.alt) parts.push("⌥");
  if (b.shift) parts.push("⇧");
  if (b.super_key) parts.push("⌘");
  parts.push(b.key.replace(/^Key/, "").replace(/^Digit/, ""));
  return parts.join(" ");
}

interface QuickRuleDef {
  rule: ChordRule;
  dirBadge: string;
  zhTitle: string;
  enTitle: string;
  shortcutPreview: string;
}

const QUICK_RULES: QuickRuleDef[] = [
  {
    dirBadge: "Mac → Win",
    zhTitle: "CapsLock 切换 Windows 中英文",
    enTitle: "CapsLock switches Windows IME",
    shortcutPreview: "⇪ → Shift",
    rule: {
      id: "ime-mac-capslock-to-win-shift",
      name: "IME: Mac CapsLock → Win Shift Tap (中/英)",
      enabled: true,
      direction: "mac-to-windows",
      trigger: { mods: { ctrl: false, alt: false, shift: false, super_key: false }, key: "CapsLock" },
      target: { mods: { ctrl: false, alt: false, shift: false, super_key: false }, key: "ShiftLeft" },
      app_filter: [],
    },
  },
  {
    dirBadge: "Mac → Win",
    zhTitle: "Ctrl+Space 切换 Windows 输入法",
    enTitle: "Ctrl+Space switches Windows input source",
    shortcutPreview: "⌃ Space → ⊞ Space",
    rule: {
      id: "ime-mac-ctrl-space-to-win-space",
      name: "IME: Mac Ctrl+Space → Win+Space",
      enabled: true,
      direction: "mac-to-windows",
      trigger: { mods: { ctrl: true, alt: false, shift: false, super_key: false }, key: "Space" },
      target: { mods: { ctrl: false, alt: false, shift: false, super_key: true }, key: "Space" },
      app_filter: [],
    },
  },
  {
    dirBadge: "Mac → Win",
    zhTitle: "⌘Q 关闭 Windows 窗口",
    enTitle: "⌘Q closes Windows apps",
    shortcutPreview: "⌘ Q → Alt F4",
    rule: {
      id: "quit-cmd-q-to-alt-f4",
      name: "Quit App: Mac Cmd+Q → Win Alt+F4",
      enabled: true,
      direction: "mac-to-windows",
      trigger: { mods: { ctrl: false, alt: false, shift: false, super_key: true }, key: "KeyQ" },
      target: { mods: { ctrl: false, alt: true, shift: false, super_key: false }, key: "F4" },
      app_filter: [],
    },
  },
  {
    dirBadge: "Mac → Win",
    zhTitle: "⌘Space 唤起 Windows 搜索启动器",
    enTitle: "⌘Space opens Windows Launcher",
    shortcutPreview: "⌘ Space → Alt Space",
    rule: {
      id: "launcher-cmd-space-to-alt-space",
      name: "Launcher: Mac Cmd+Space → Win Alt+Space",
      enabled: true,
      direction: "mac-to-windows",
      trigger: { mods: { ctrl: false, alt: false, shift: false, super_key: true }, key: "Space" },
      target: { mods: { ctrl: false, alt: true, shift: false, super_key: false }, key: "Space" },
      app_filter: [],
    },
  },
  {
    dirBadge: "Win → Mac",
    zhTitle: "Alt+Tab 切换 Mac 应用",
    enTitle: "Alt+Tab switches macOS apps",
    shortcutPreview: "Alt Tab → ⌘ Tab",
    rule: {
      id: "switch-win-alt-tab-to-mac-cmd-tab",
      name: "Switch App: Win Alt+Tab → Mac Cmd+Tab",
      enabled: true,
      direction: "windows-to-mac",
      trigger: { mods: { ctrl: false, alt: true, shift: false, super_key: false }, key: "Tab" },
      target: { mods: { ctrl: false, alt: false, shift: false, super_key: true }, key: "Tab" },
      app_filter: [],
    },
  },
];

type ModifierSlotId = "ctrl" | "alt" | "super" | "caps";
type ModifierTargetId = "ctrl" | "alt" | "super" | "caps" | "escape";

const SLOT_KEYCODES: Record<ModifierSlotId, { left: string; right?: string }> = {
  ctrl: { left: "ControlLeft", right: "ControlRight" },
  alt: { left: "AltLeft", right: "AltRight" },
  super: { left: "SuperLeft", right: "SuperRight" },
  caps: { left: "CapsLock" },
};

function targetCodeForSide(target: ModifierTargetId, isRight: boolean): string {
  switch (target) {
    case "ctrl":
      return isRight ? "ControlRight" : "ControlLeft";
    case "alt":
      return isRight ? "AltRight" : "AltLeft";
    case "super":
      return isRight ? "SuperRight" : "SuperLeft";
    case "caps":
      return "CapsLock";
    case "escape":
      return "Escape";
  }
}

function keyCodeToTargetId(code: string | undefined, fallback: ModifierSlotId): ModifierTargetId {
  switch (code) {
    case "ControlLeft":
    case "ControlRight":
      return "ctrl";
    case "AltLeft":
    case "AltRight":
      return "alt";
    case "SuperLeft":
    case "SuperRight":
      return "super";
    case "CapsLock":
      return "caps";
    case "Escape":
      return "escape";
    default:
      return fallback;
  }
}

export const KeyboardScrollView: React.FC<KeyboardScrollViewProps> = ({
  locale,
  localOs,
  keyRules,
  mouseWheel,
  trackpad,
  gestureMode,
  gestureRules,
  hotkeys,
  highlightId,
  onUpdateKeyRules,
  onUpdateScroll,
  onGestureModeChange,
  onUpdateGestureRules,
  onUpdateHotkeys,
}) => {
  const t = COPY[locale];
  const isMac = localOs === "MacOS";
  const [fineTuneOpen, setFineTuneOpen] = useState(false);
  const [gestureMapOpen, setGestureMapOpen] = useState(false);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [mapDir, setMapDir] = useState<"mac_to_windows_remaps" | "windows_to_mac_remaps">(
    "mac_to_windows_remaps"
  );
  const [recordingHotkey, setRecordingHotkey] = useState<keyof HotkeysConfig | null>(null);

  useEffect(() => {
    if (!recordingHotkey) return;
    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.code === "Escape" && !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey) {
        setRecordingHotkey(null);
        return;
      }
      if (
        [
          "ControlLeft",
          "ControlRight",
          "AltLeft",
          "AltRight",
          "ShiftLeft",
          "ShiftRight",
          "MetaLeft",
          "MetaRight",
        ].includes(e.code)
      ) {
        return;
      }
      onUpdateHotkeys({
        [recordingHotkey]: {
          ctrl: e.ctrlKey,
          alt: e.altKey,
          shift: e.shiftKey,
          super_key: e.metaKey,
          key: browserCodeToKeyCode(e.code),
        },
      });
      setRecordingHotkey(null);
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [recordingHotkey, onUpdateHotkeys]);

  const hl = (id: string) => (highlightId === id ? "setting-highlight" : "");

  const m2wKeys = Object.keys(keyRules.mac_to_windows_remaps);
  const w2mKeys = Object.keys(keyRules.windows_to_mac_remaps);

  const isNative =
    !keyRules.swap_super_control_cross_os && m2wKeys.length === 0 && w2mKeys.length === 0;
  const isPhysical =
    !keyRules.swap_super_control_cross_os &&
    m2wKeys.length === 4 &&
    w2mKeys.length === 4 &&
    keyRules.mac_to_windows_remaps.SuperLeft === "AltLeft" &&
    keyRules.mac_to_windows_remaps.AltLeft === "SuperLeft" &&
    keyRules.windows_to_mac_remaps.AltLeft === "SuperLeft" &&
    keyRules.windows_to_mac_remaps.SuperLeft === "AltLeft";
  const isCustom = !isNative && !isPhysical;

  const applyNative = () => {
    onUpdateKeyRules(
      {
        ...keyRules,
        mac_to_windows_remaps: {},
        windows_to_mac_remaps: {},
        swap_super_control_cross_os: false,
      },
      locale === "zh" ? "已恢复按按键名称映射" : "Applied By Key Name preset"
    );
  };

  const applyPhysical = () => {
    onUpdateKeyRules(
      {
        ...keyRules,
        mac_to_windows_remaps: {
          SuperLeft: "AltLeft",
          SuperRight: "AltRight",
          AltLeft: "SuperLeft",
          AltRight: "SuperRight",
        },
        windows_to_mac_remaps: {
          AltLeft: "SuperLeft",
          AltRight: "SuperRight",
          SuperLeft: "AltLeft",
          SuperRight: "AltRight",
        },
        swap_super_control_cross_os: false,
      },
      locale === "zh" ? "已切换为按拇指位置映射" : "Applied By Thumb Position preset"
    );
  };

  const resolveEffectiveTarget = (
    bucket: "mac_to_windows_remaps" | "windows_to_mac_remaps",
    slot: ModifierSlotId
  ): ModifierTargetId => {
    const leftCode = SLOT_KEYCODES[slot].left;
    const explicit = keyRules[bucket][leftCode];
    if (explicit) return keyCodeToTargetId(explicit, slot);
    if (keyRules.swap_super_control_cross_os) {
      if (slot === "ctrl") return "super";
      if (slot === "super") return "ctrl";
    }
    return slot;
  };

  const setCustomModifier = (
    bucket: "mac_to_windows_remaps" | "windows_to_mac_remaps",
    slot: ModifierSlotId,
    target: ModifierTargetId
  ) => {
    const nextM2W = { ...keyRules.mac_to_windows_remaps };
    const nextW2M = { ...keyRules.windows_to_mac_remaps };
    const targetMap = bucket === "mac_to_windows_remaps" ? nextM2W : nextW2M;
    const codes = SLOT_KEYCODES[slot];
    if (target === slot) {
      delete targetMap[codes.left];
      if (codes.right) delete targetMap[codes.right];
    } else {
      targetMap[codes.left] = targetCodeForSide(target, false);
      if (codes.right) targetMap[codes.right] = targetCodeForSide(target, true);
    }
    onUpdateKeyRules({
      ...keyRules,
      mac_to_windows_remaps: nextM2W,
      windows_to_mac_remaps: nextW2M,
      swap_super_control_cross_os: false,
    });
  };

  const toggleQuickRule = (def: QuickRuleDef, enabled: boolean) => {
    const exists = keyRules.chord_rules.some((r) => r.id === def.rule.id);
    const nextRules = enabled
      ? exists
        ? keyRules.chord_rules.map((r) => (r.id === def.rule.id ? { ...r, enabled: true } : r))
        : [...keyRules.chord_rules, def.rule]
      : keyRules.chord_rules.filter((r) => r.id !== def.rule.id);
    onUpdateKeyRules({ ...keyRules, chord_rules: nextRules });
  };

  const macToWinRows: Array<{ slot: ModifierSlotId; sourceLabel: string }> = [
    { slot: "ctrl", sourceLabel: "⌃ Control" },
    { slot: "alt", sourceLabel: "⌥ Option" },
    { slot: "super", sourceLabel: "⌘ Command" },
    { slot: "caps", sourceLabel: "⇪ Caps Lock" },
  ];
  const winToMacRows: Array<{ slot: ModifierSlotId; sourceLabel: string }> = [
    { slot: "ctrl", sourceLabel: "Ctrl" },
    { slot: "super", sourceLabel: "⊞ Win" },
    { slot: "alt", sourceLabel: "Alt" },
    { slot: "caps", sourceLabel: "Caps Lock" },
  ];
  const winTargetOptions: Array<{ value: ModifierTargetId; label: string }> = [
    { value: "ctrl", label: "Ctrl" },
    { value: "alt", label: "Alt" },
    { value: "super", label: "⊞ Win" },
    { value: "caps", label: "Caps Lock" },
    { value: "escape", label: "Esc" },
  ];
  const macTargetOptions: Array<{ value: ModifierTargetId; label: string }> = [
    { value: "ctrl", label: "⌃ Control" },
    { value: "alt", label: "⌥ Option" },
    { value: "super", label: "⌘ Command" },
    { value: "caps", label: "⇪ Caps Lock" },
    { value: "escape", label: "Esc" },
  ];

  const customGestureCount = Object.values(gestureRules.mappings ?? {}).filter(
    (a) => a && a.kind !== "default"
  ).length;

  return (
    <div className="max-w-[740px] mx-auto space-y-5 pb-8">
      <PageHeader title={t.keyboard.title} subtitle={t.keyboard.subtitle} />

      {/* 1. Modifier Preset + Optional Inline Fine-Tune */}
      <section id="setting-modifiers" className={`space-y-2 ${hl("setting-modifiers")}`}>
        <div className="flex items-center justify-between px-0.5">
          <h3 className="text-[12px] font-semibold text-[var(--text-secondary)]">
            {t.keyboard.presetTitle}
          </h3>
          <div className="flex items-center gap-2">
            {isCustom && (
              <span className="text-[11px] font-medium px-1.5 py-0.5 rounded bg-[var(--accent-soft)] text-[var(--accent)]">
                {t.keyboard.customBadge}
              </span>
            )}
            <button
              type="button"
              onClick={() => setFineTuneOpen((v) => !v)}
              className="text-[11.5px] font-medium text-[var(--accent)] hover:underline cursor-pointer"
            >
              {fineTuneOpen
                ? locale === "zh"
                  ? "收起单键微调"
                  : "Hide per-key"
                : locale === "zh"
                ? "微调单个修饰键"
                : "Customize keys"}
            </button>
          </div>
        </div>

        <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
          <button
            type="button"
            onClick={applyNative}
            className={`text-left rounded-xl border p-3.5 transition cursor-pointer bg-[var(--bg-card)] space-y-2 ${
              isNative
                ? "border-[var(--accent)] ring-1 ring-[var(--accent)]/25"
                : "border-[var(--border-hairline)] hover:border-[var(--border-strong)]"
            }`}
          >
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-1.5">
                <span className="text-[13px] font-semibold text-[var(--text-primary)]">
                  {t.keyboard.presetNativeTitle}
                </span>
                <span className="text-[10px] font-medium px-1.5 py-0.5 rounded bg-[var(--bg-input)] text-[var(--text-secondary)]">
                  {t.keyboard.presetNativeBadge}
                </span>
              </div>
              {isNative && <Check className="w-3.5 h-3.5 text-[var(--accent)]" />}
            </div>
            <p className="text-[11.5px] text-[var(--text-secondary)]">
              {t.keyboard.presetNativeDesc}
            </p>
          </button>

          <button
            type="button"
            onClick={applyPhysical}
            className={`text-left rounded-xl border p-3.5 transition cursor-pointer bg-[var(--bg-card)] space-y-2 ${
              isPhysical
                ? "border-[var(--accent)] ring-1 ring-[var(--accent)]/25"
                : "border-[var(--border-hairline)] hover:border-[var(--border-strong)]"
            }`}
          >
            <div className="flex items-center justify-between">
              <span className="text-[13px] font-semibold text-[var(--text-primary)]">
                {t.keyboard.presetPhysicalTitle}
              </span>
              {isPhysical && <Check className="w-3.5 h-3.5 text-[var(--accent)]" />}
            </div>
            <p className="text-[11.5px] text-[var(--text-secondary)]">
              {t.keyboard.presetPhysicalDesc}
            </p>
          </button>
        </div>

        {fineTuneOpen && (
          <SettingsGroup>
            <div className="px-4 py-2.5 flex items-center justify-between gap-2 bg-[var(--bg-card-subtle)]">
              <AppleSegmented
                size="sm"
                value={mapDir}
                onChange={setMapDir}
                options={[
                  { value: "mac_to_windows_remaps", label: t.keyboard.dirMacToWin },
                  { value: "windows_to_mac_remaps", label: t.keyboard.dirWinToMac },
                ]}
              />
              {!isNative && (
                <button
                  type="button"
                  onClick={applyNative}
                  className="inline-flex items-center gap-1 text-[11.5px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] cursor-pointer"
                >
                  <RotateCcw className="w-3 h-3" />
                  {t.keyboard.resetCustom}
                </button>
              )}
            </div>
            {(mapDir === "mac_to_windows_remaps" ? macToWinRows : winToMacRows).map((row) => {
              const current = resolveEffectiveTarget(mapDir, row.slot);
              const options =
                mapDir === "mac_to_windows_remaps" ? winTargetOptions : macTargetOptions;
              return (
                <SettingsRow
                  key={`${mapDir}-${row.slot}`}
                  title={row.sourceLabel}
                  right={
                    <div className="flex items-center gap-2">
                      <ArrowRight className="w-3.5 h-3.5 text-[var(--text-tertiary)]" />
                      <select
                        aria-label={`${mapDir}-${row.slot}`}
                        value={current}
                        onChange={(e) =>
                          setCustomModifier(mapDir, row.slot, e.target.value as ModifierTargetId)
                        }
                        className="rounded-md border border-[var(--border-strong)] bg-[var(--bg-card)] px-2 py-1 text-[12px] text-[var(--text-primary)] cursor-pointer focus:outline-none focus:border-[var(--accent)]"
                      >
                        {options.map((opt) => (
                          <option key={opt.value} value={opt.value}>
                            {opt.label}
                          </option>
                        ))}
                      </select>
                    </div>
                  }
                />
              );
            })}
          </SettingsGroup>
        )}
      </section>

      {/* 2. Quick Cross-OS Shortcuts */}
      <div id="setting-quick-rules" className={hl("setting-quick-rules")}>
        <SettingsGroup title={t.keyboard.quickRulesTitle}>
          {QUICK_RULES.map((def) => {
            const active = keyRules.chord_rules.some((r) => r.id === def.rule.id && r.enabled);
            return (
              <SettingsRow
                key={def.rule.id}
                title={
                  <div className="flex items-center gap-2 flex-wrap">
                    <span>{locale === "zh" ? def.zhTitle : def.enTitle}</span>
                    <span className="font-mono text-[10.5px] px-1.5 py-0.5 rounded bg-[var(--bg-input)] text-[var(--text-secondary)]">
                      {def.shortcutPreview}
                    </span>
                  </div>
                }
                right={
                  <AppleSwitch
                    checked={active}
                    onChange={(next) => toggleQuickRule(def, next)}
                  />
                }
              />
            );
          })}
        </SettingsGroup>
      </div>

      {/* 3. Scroll & Trackpad Gestures */}
      <div id="setting-scroll" className={hl("setting-scroll")}>
        <SettingsGroup title={t.keyboard.scrollTitle}>
          <div className="px-4 py-3 space-y-2.5">
            <div className="flex items-center justify-between gap-4">
              <div className="flex items-center gap-2 text-[13px] font-medium text-[var(--text-primary)]">
                <Mouse className="w-4 h-4 text-[var(--text-secondary)]" />
                {t.keyboard.mouseWheel}
              </div>
              <div className="flex items-center gap-3">
                <span className="text-[11.5px] text-[var(--text-secondary)]">
                  {t.keyboard.naturalScroll}
                </span>
                <AppleSwitch
                  checked={mouseWheel.invert_vertical}
                  onChange={(v) => onUpdateScroll({ ...mouseWheel, invert_vertical: v }, trackpad)}
                />
              </div>
            </div>
            <div className="flex items-center gap-3">
              <span className="text-[11.5px] text-[var(--text-secondary)] w-12">
                {t.keyboard.scrollSpeed}
              </span>
              <input
                type="range"
                min={0.5}
                max={3.0}
                step={0.1}
                value={mouseWheel.multiplier}
                onChange={(e) =>
                  onUpdateScroll({ ...mouseWheel, multiplier: Number(e.target.value) }, trackpad)
                }
                className="apple-slider flex-1"
              />
              <span className="text-[11.5px] font-mono text-[var(--text-secondary)] w-9 text-right">
                {mouseWheel.multiplier.toFixed(1)}×
              </span>
            </div>
          </div>

          <div className="px-4 py-3 space-y-2.5">
            <div className="flex items-center justify-between gap-4">
              <div className="flex items-center gap-2 text-[13px] font-medium text-[var(--text-primary)]">
                <Sliders className="w-4 h-4 text-[var(--text-secondary)]" />
                {t.keyboard.trackpad}
              </div>
              <div className="flex items-center gap-3">
                <span className="text-[11.5px] text-[var(--text-secondary)]">
                  {t.keyboard.naturalScroll}
                </span>
                <AppleSwitch
                  checked={trackpad.invert_vertical}
                  onChange={(v) => onUpdateScroll(mouseWheel, { ...trackpad, invert_vertical: v })}
                />
              </div>
            </div>
            <div className="flex items-center gap-3">
              <span className="text-[11.5px] text-[var(--text-secondary)] w-12">
                {t.keyboard.scrollSpeed}
              </span>
              <input
                type="range"
                min={0.5}
                max={3.0}
                step={0.1}
                value={trackpad.multiplier}
                onChange={(e) =>
                  onUpdateScroll(mouseWheel, { ...trackpad, multiplier: Number(e.target.value) })
                }
                className="apple-slider flex-1"
              />
              <span className="text-[11.5px] font-mono text-[var(--text-secondary)] w-9 text-right">
                {trackpad.multiplier.toFixed(1)}×
              </span>
            </div>
          </div>

          {isMac && (
            <div id="setting-gestures" className={hl("setting-gestures")}>
              <SettingsRow
                title={t.keyboard.gesturesLabel}
                description={t.keyboard.gesturesDesc}
                right={
                  <AppleSegmented<GestureMode>
                    size="sm"
                    value={gestureMode}
                    onChange={onGestureModeChange}
                    options={[
                      { value: "off", label: t.keyboard.gestureOff },
                      { value: "multitouch", label: t.keyboard.gestureShortcut },
                      { value: "multitouch-dock", label: t.keyboard.gestureDock },
                    ]}
                  />
                }
              />
              {gestureMode !== "off" && (
                <div className="border-t border-[var(--border-hairline)]">
                  <button
                    type="button"
                    onClick={() => setGestureMapOpen((v) => !v)}
                    className="w-full flex items-center justify-between px-4 py-2 text-left text-[12px] text-[var(--text-secondary)] hover:bg-[var(--bg-card-subtle)] cursor-pointer transition"
                  >
                    <span className="flex items-center gap-2 font-medium">
                      <span>{t.keyboard.gestureCustomTitle}</span>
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
                    <div className="bg-[var(--bg-card-subtle)] border-t border-[var(--border-hairline)]">
                      <GestureRulesEditor
                        locale={locale}
                        rules={gestureRules}
                        onChange={onUpdateGestureRules}
                      />
                    </div>
                  )}
                </div>
              )}
            </div>
          )}
        </SettingsGroup>
      </div>

      {/* 4. Global Hotkeys with Press-to-Record */}
      <div id="setting-shortcuts" className={hl("setting-shortcuts")}>
        <SettingsGroup title={t.keyboard.shortcutsTitle}>
          {(
            [
              { key: "switch_host" as const, label: t.keyboard.scSwitch, binding: hotkeys.switch_host },
              { key: "cursor_lock" as const, label: t.keyboard.scLock, binding: hotkeys.cursor_lock },
              {
                key: "pause" as const,
                label: t.keyboard.scPause,
                binding: hotkeys.pause ?? {
                  ctrl: true,
                  alt: true,
                  shift: false,
                  super_key: false,
                  key: "KeyP",
                },
              },
            ] as const
          ).map((item) => {
            const isRec = recordingHotkey === item.key;
            return (
              <SettingsRow
                key={item.key}
                title={item.label}
                right={
                  <div className="flex items-center gap-2">
                    <Kbd active={isRec}>{formatHotkey(item.binding)}</Kbd>
                    <button
                      type="button"
                      onClick={() => setRecordingHotkey(isRec ? null : item.key)}
                      className={`inline-flex items-center gap-1 rounded-md border px-2 py-1 text-[11.5px] font-medium transition cursor-pointer ${
                        isRec
                          ? "border-[var(--red)] bg-[var(--red-soft)] text-[var(--red)]"
                          : "border-[var(--border-hairline)] bg-[var(--bg-card)] hover:bg-[var(--bg-input)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                      }`}
                    >
                      <Radio className="w-3 h-3" />
                      {isRec ? t.keyboard.recordingHotkey : t.keyboard.recordHotkey}
                    </button>
                  </div>
                }
              />
            );
          })}
          <SettingsRow
            title={t.keyboard.scEscape}
            right={<Kbd>{t.keyboard.scEscapeKeys}</Kbd>}
          />
        </SettingsGroup>
      </div>

      {/* 5. Collapsible Advanced Custom Keymap Studio */}
      <SettingsGroup>
        <button
          type="button"
          onClick={() => setAdvancedOpen((v) => !v)}
          className="w-full flex items-center justify-between px-4 py-3 text-left hover:bg-[var(--bg-card-subtle)] transition cursor-pointer"
        >
          <div>
            <div className="text-[13px] font-medium text-[var(--text-primary)]">
              {t.keyboard.advancedTitle}
            </div>
            <div className="text-[11.5px] text-[var(--text-secondary)] mt-0.5">
              {t.keyboard.advancedDesc}
            </div>
          </div>
          {advancedOpen ? (
            <ChevronDown className="w-4 h-4 text-[var(--text-secondary)]" />
          ) : (
            <ChevronRight className="w-4 h-4 text-[var(--text-secondary)]" />
          )}
        </button>

        {advancedOpen && (
          <div className="p-4 bg-[var(--bg-card-subtle)]">
            <KeymapPanel locale={locale} keyRules={keyRules} onUpdate={onUpdateKeyRules} />
          </div>
        )}
      </SettingsGroup>
    </div>
  );
};
