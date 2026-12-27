import React, { useState } from "react";
import {
  ArrowRight,
  Check,
  ChevronDown,
  ChevronRight,
  Mouse,
  RotateCcw,
  Sliders,
} from "lucide-react";
import { COPY, type Locale } from "../i18n";
import type {
  ChordRule,
  GestureMode,
  HotkeyBinding,
  HotkeysConfig,
  KeyRuleConfig,
  OsKind,
  ScrollProfile,
} from "../types";
import { AppleSegmented, AppleSwitch, SettingsGroup, SettingsRow } from "./AppleControls";
import { KeymapPanel } from "./KeymapPanel";

interface KeyboardScrollViewProps {
  locale: Locale;
  localOs: OsKind;
  keyRules: KeyRuleConfig;
  mouseWheel: ScrollProfile;
  trackpad: ScrollProfile;
  gestureMode: GestureMode;
  hotkeys: HotkeysConfig;
  highlightId: string | null;
  onUpdateKeyRules: (next: KeyRuleConfig, toastMsg?: string) => void;
  onUpdateScroll: (mouseWheel: ScrollProfile, trackpad: ScrollProfile) => void;
  onGestureModeChange: (mode: GestureMode) => void;
  onUpdateHotkeys: (patch: Partial<HotkeysConfig>) => void;
}

const SWITCH_PRESETS: { id: string; label: string; binding: HotkeyBinding }[] = [
  {
    id: "ctrl+alt+Tab",
    label: "⌃ ⌥ Tab",
    binding: { ctrl: true, alt: true, shift: false, super_key: false, key: "Tab" },
  },
  {
    id: "alt+shift+KeyS",
    label: "⌥ ⇧ S",
    binding: { ctrl: false, alt: true, shift: true, super_key: false, key: "KeyS" },
  },
  {
    id: "ctrl+shift+Tab",
    label: "⌃ ⇧ Tab",
    binding: { ctrl: true, alt: false, shift: true, super_key: false, key: "Tab" },
  },
  {
    id: "F12",
    label: "F12",
    binding: { ctrl: false, alt: false, shift: false, super_key: false, key: "F12" },
  },
];

const LOCK_PRESETS: { id: string; label: string; binding: HotkeyBinding }[] = [
  {
    id: "ctrl+alt+KeyL",
    label: "⌃ ⌥ L",
    binding: { ctrl: true, alt: true, shift: false, super_key: false, key: "KeyL" },
  },
  {
    id: "ctrl+shift+KeyL",
    label: "⌃ ⇧ L",
    binding: { ctrl: true, alt: false, shift: true, super_key: false, key: "KeyL" },
  },
  {
    id: "ScrollLock",
    label: "ScrollLock",
    binding: { ctrl: false, alt: false, shift: false, super_key: false, key: "ScrollLock" },
  },
];

const PAUSE_PRESETS = [
  { label: "Ctrl + Alt + P", alt: true, shift: false },
  { label: "Ctrl + Shift + P", alt: false, shift: true },
  { label: "Ctrl + Alt + Shift + P", alt: true, shift: true },
].map(({ label, alt, shift }) => ({
  label, binding: { ctrl: true, alt, shift, super_key: false, key: "KeyP" },
}));

function bindingId(b: HotkeyBinding): string {
  const mods: string[] = [];
  if (b.ctrl) mods.push("ctrl");
  if (b.alt) mods.push("alt");
  if (b.shift) mods.push("shift");
  if (b.super_key) mods.push("super");
  mods.push(b.key);
  return mods.join("+");
}

interface QuickRuleDef {
  rule: ChordRule;
  dirBadge: string;
  zhTitle: string;
  zhDesc: string;
  enTitle: string;
  enDesc: string;
}

const QUICK_RULES: QuickRuleDef[] = [
  {
    dirBadge: "Mac → Win",
    zhTitle: "按 CapsLock 切换 Windows 中英文",
    zhDesc: "延续 Mac 习惯：轻按大写键在 Windows 上切换输入法中/英文",
    enTitle: "CapsLock switches Windows IME (CN/EN)",
    enDesc: "Tap CapsLock on your Mac keyboard to toggle Windows CJK input mode",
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
    zhTitle: "按 Ctrl+Space 切换 Windows 输入法",
    zhDesc: "用 Mac 的 Ctrl+空格 切换 Windows 的不同输入法（等同 Win+空格）",
    enTitle: "Ctrl+Space switches Windows input source",
    enDesc: "Use macOS Ctrl+Space to cycle Windows keyboard layouts (Win+Space)",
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
    zhTitle: "按 ⌘Q 关闭 Windows 程序",
    zhDesc: "用 Mac 的 ⌘Q 直接关闭当前 Windows 窗口（等同 Alt+F4）",
    enTitle: "⌘Q quits Windows apps (Alt+F4)",
    enDesc: "Close Windows applications naturally using ⌘Q from macOS",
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
    zhTitle: "按 ⌘Space 唤起 Windows 搜索启动器",
    zhDesc: "映射为 Alt+空格，方便唤起 PowerToys Run / Flow Launcher 等搜索框",
    enTitle: "⌘Space opens Windows Launcher (Alt+Space)",
    enDesc: "Trigger PowerToys Run / Spotlight-style launchers on Windows",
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
    zhTitle: "按 Alt+Tab 切换 Mac 应用",
    zhDesc: "用 Windows 键盘控制 Mac 时，按 Alt+Tab 即可切换 Mac 窗口（等同 ⌘Tab）",
    enTitle: "Alt+Tab switches macOS apps (⌘Tab)",
    enDesc: "Use familiar Alt+Tab when controlling macOS from a Windows keyboard",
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

function labelForTarget(
  target: string,
  os: "mac" | "windows",
  locale: Locale
): string {
  const zh = locale === "zh";
  switch (target) {
    case "ctrl":
      return "Ctrl";
    case "alt":
      return os === "mac" ? (zh ? "Option" : "Option") : "Alt";
    case "super":
      return os === "mac" ? "Cmd" : "Win";
    case "caps":
      return "Caps Lock";
    case "escape":
      return "Esc";
    default:
      return target;
  }
}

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

const KeyPairPill: React.FC<{ left: string; right: string }> = ({ left, right }) => (
  <span className="inline-flex items-center gap-1 rounded-md bg-[var(--bg-input)] border border-[var(--border-hairline)] px-1.5 py-0.5 font-mono text-[10.5px] text-[var(--text-primary)]">
    <span>{left}</span>
    <span className="text-[var(--text-tertiary)]">↔</span>
    <span>{right}</span>
  </span>
);

export const KeyboardScrollView: React.FC<KeyboardScrollViewProps> = ({
  locale,
  localOs,
  keyRules,
  mouseWheel,
  trackpad,
  gestureMode,
  hotkeys,
  highlightId,
  onUpdateKeyRules,
  onUpdateScroll,
  onGestureModeChange,
  onUpdateHotkeys,
}) => {
  const t = COPY[locale];
  const isMac = localOs === "MacOS";
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [mapDir, setMapDir] = useState<"mac_to_windows_remaps" | "windows_to_mac_remaps">(
    "mac_to_windows_remaps"
  );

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
    keyRules.mac_to_windows_remaps.SuperRight === "AltRight" &&
    keyRules.mac_to_windows_remaps.AltLeft === "SuperLeft" &&
    keyRules.mac_to_windows_remaps.AltRight === "SuperRight" &&
    keyRules.windows_to_mac_remaps.AltLeft === "SuperLeft" &&
    keyRules.windows_to_mac_remaps.AltRight === "SuperRight" &&
    keyRules.windows_to_mac_remaps.SuperLeft === "AltLeft" &&
    keyRules.windows_to_mac_remaps.SuperRight === "AltRight";
  const isCustom = !isNative && !isPhysical;

  const applyNative = () => {
    onUpdateKeyRules(
      {
        ...keyRules,
        mac_to_windows_remaps: {},
        windows_to_mac_remaps: {},
        swap_super_control_cross_os: false,
      },
      locale === "zh"
        ? "已切换为按按键名称对应（Option↔Alt，Cmd↔Win）"
        : "Applied Match by Key Name preset"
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
      locale === "zh"
        ? "已切换为按大拇指位置对应（Cmd↔Alt，Option↔Win）"
        : "Applied Match by Thumb Position preset"
    );
  };

  const resolveEffectiveTarget = (
    bucket: "mac_to_windows_remaps" | "windows_to_mac_remaps",
    slot: ModifierSlotId
  ): ModifierTargetId => {
    const leftCode = SLOT_KEYCODES[slot].left;
    const explicit = keyRules[bucket][leftCode];
    if (explicit) {
      return keyCodeToTargetId(explicit, slot);
    }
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
    if (keyRules.swap_super_control_cross_os) {
      for (const map of [nextM2W, nextW2M]) {
        if (!map.SuperLeft) map.SuperLeft = "ControlLeft";
        if (!map.SuperRight) map.SuperRight = "ControlRight";
        if (!map.ControlLeft) map.ControlLeft = "SuperLeft";
        if (!map.ControlRight) map.ControlRight = "SuperRight";
      }
    }
    const targetMap = bucket === "mac_to_windows_remaps" ? nextM2W : nextW2M;
    const codes = SLOT_KEYCODES[slot];
    if (target === slot) {
      delete targetMap[codes.left];
      if (codes.right) delete targetMap[codes.right];
    } else {
      targetMap[codes.left] = targetCodeForSide(target, false);
      if (codes.right) {
        targetMap[codes.right] = targetCodeForSide(target, true);
      }
    }
    onUpdateKeyRules(
      {
        ...keyRules,
        mac_to_windows_remaps: nextM2W,
        windows_to_mac_remaps: nextW2M,
        swap_super_control_cross_os: false,
      },
      locale === "zh" ? "已更新修饰键映射" : "Updated custom modifier mapping"
    );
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

  const toggleQuickRule = (def: QuickRuleDef, enabled: boolean) => {
    const exists = keyRules.chord_rules.some((r) => r.id === def.rule.id);
    let nextRules: ChordRule[];
    if (enabled) {
      nextRules = exists
        ? keyRules.chord_rules.map((r) => (r.id === def.rule.id ? { ...r, enabled: true } : r))
        : [...keyRules.chord_rules, def.rule];
    } else {
      nextRules = keyRules.chord_rules.filter((r) => r.id !== def.rule.id);
    }
    onUpdateKeyRules({ ...keyRules, chord_rules: nextRules });
  };

  return (
    <div className="max-w-[760px] mx-auto space-y-6 pb-8">
      <div>
        <h1 className="text-[22px] font-semibold tracking-tight text-[var(--text-primary)]">
          {t.keyboard.title}
        </h1>
        <p className="text-[13px] text-[var(--text-secondary)] mt-0.5">{t.keyboard.subtitle}</p>
      </div>

      {/* 1. Modifier Key Presets with Visual Keycap Comparison */}
      <section id="setting-modifiers" className={`space-y-2.5 ${hl("setting-modifiers")}`}>
        <div className="flex items-start justify-between gap-2 px-1">
          <div>
            <h3 className="text-[13px] font-semibold text-[var(--text-primary)]">
              {t.keyboard.presetTitle}
            </h3>
            <p className="text-[12px] text-[var(--text-secondary)] mt-0.5">
              {t.keyboard.presetSubtitle}
            </p>
          </div>
          {isCustom && (
            <span className="text-[11px] font-semibold px-2 py-0.5 rounded-full bg-[var(--accent-soft)] text-[var(--accent)] shrink-0">
              {t.keyboard.customBadge}
            </span>
          )}
        </div>
        <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <button
            type="button"
            onClick={applyNative}
            className={`text-left rounded-xl border p-4 transition cursor-pointer bg-[var(--bg-card)] space-y-2.5 ${
              isNative
                ? "border-[var(--accent)] ring-2 ring-[var(--accent-soft)]"
                : "border-[var(--border-hairline)] hover:border-[var(--border-strong)]"
            }`}
            style={{ boxShadow: "var(--shadow-card)" }}
          >
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-2">
                <span className="text-[14px] font-semibold text-[var(--text-primary)]">
                  {t.keyboard.presetNativeTitle}
                </span>
                <span className="text-[10px] font-semibold px-1.5 py-0.5 rounded-full bg-[var(--accent-soft)] text-[var(--accent)]">
                  {t.keyboard.presetNativeBadge}
                </span>
              </div>
              {isNative && (
                <span className="w-5 h-5 rounded-full bg-[var(--accent)] text-white flex items-center justify-center">
                  <Check className="w-3 h-3" />
                </span>
              )}
            </div>
            <div className="flex flex-wrap gap-1.5">
              <KeyPairPill left="⌃ Ctrl" right="Ctrl" />
              <KeyPairPill left="⌥ Opt" right="Alt" />
              <KeyPairPill left="⌘ Cmd" right="⊞ Win" />
            </div>
            <p className="text-[12px] text-[var(--text-secondary)] leading-relaxed">
              {t.keyboard.presetNativeDesc}
            </p>
          </button>

          <button
            type="button"
            onClick={applyPhysical}
            className={`text-left rounded-xl border p-4 transition cursor-pointer bg-[var(--bg-card)] space-y-2.5 ${
              isPhysical
                ? "border-[var(--accent)] ring-2 ring-[var(--accent-soft)]"
                : "border-[var(--border-hairline)] hover:border-[var(--border-strong)]"
            }`}
            style={{ boxShadow: "var(--shadow-card)" }}
          >
            <div className="flex items-center justify-between">
              <span className="text-[14px] font-semibold text-[var(--text-primary)]">
                {t.keyboard.presetPhysicalTitle}
              </span>
              {isPhysical && (
                <span className="w-5 h-5 rounded-full bg-[var(--accent)] text-white flex items-center justify-center">
                  <Check className="w-3 h-3" />
                </span>
              )}
            </div>
            <div className="flex flex-wrap gap-1.5">
              <KeyPairPill left="⌃ Ctrl" right="Ctrl" />
              <KeyPairPill left="⌘ Cmd" right="Alt" />
              <KeyPairPill left="⌥ Opt" right="⊞ Win" />
            </div>
            <p className="text-[12px] text-[var(--text-secondary)] leading-relaxed">
              {t.keyboard.presetPhysicalDesc}
            </p>
          </button>
        </div>
      </section>

      <SettingsGroup title={t.keyboard.keymapTableTitle} subtitle={t.keyboard.keymapTableDesc}>
        <div className="overflow-x-auto">
          <table className="w-full text-left text-[12.5px]">
            <thead>
              <tr className="text-[var(--text-secondary)]">
                <th className="px-4 py-2 font-medium">{t.keyboard.keymapColPress}</th>
                <th className="px-4 py-2 font-medium">{t.keyboard.keymapColMacToWin}</th>
                <th className="px-4 py-2 font-medium">{t.keyboard.keymapColWinToMac}</th>
              </tr>
            </thead>
            <tbody>
              {[
                ["Ctrl", resolveEffectiveTarget("mac_to_windows_remaps", "ctrl"), resolveEffectiveTarget("windows_to_mac_remaps", "ctrl")],
                ["Option / Alt", resolveEffectiveTarget("mac_to_windows_remaps", "alt"), resolveEffectiveTarget("windows_to_mac_remaps", "alt")],
                ["Cmd / Win", resolveEffectiveTarget("mac_to_windows_remaps", "super"), resolveEffectiveTarget("windows_to_mac_remaps", "super")],
                ["Caps Lock", resolveEffectiveTarget("mac_to_windows_remaps", "caps"), resolveEffectiveTarget("windows_to_mac_remaps", "caps")],
              ].map(([press, macToWin, winToMac]) => (
                <tr key={press} className="border-t border-[var(--border-hairline)]">
                  <td className="px-4 py-2 text-[var(--text-primary)]">{press}</td>
                  <td className="px-4 py-2">{labelForTarget(macToWin, "windows", locale)}</td>
                  <td className="px-4 py-2">{labelForTarget(winToMac, "mac", locale)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </SettingsGroup>

      {/* 2. Per-Direction Custom Modifier Mapper */}
      <SettingsGroup title={t.keyboard.customMapTitle} subtitle={t.keyboard.customMapDesc}>
        <div className="px-4 py-3 flex flex-wrap items-center justify-between gap-2 bg-[var(--bg-card-subtle)]">
          <AppleSegmented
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
              className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-card)] hover:bg-[var(--bg-card-subtle)] text-[12px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] transition cursor-pointer"
            >
              <RotateCcw className="w-3.5 h-3.5" />
              {t.keyboard.resetCustom}
            </button>
          )}
        </div>

        {(mapDir === "mac_to_windows_remaps" ? macToWinRows : winToMacRows).map((row) => {
          const current = resolveEffectiveTarget(mapDir, row.slot);
          const options =
            mapDir === "mac_to_windows_remaps" ? winTargetOptions : macTargetOptions;
          const modified = current !== row.slot;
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
                    className={`rounded-lg border px-2.5 py-1 text-[12.5px] font-medium bg-[var(--bg-card)] text-[var(--text-primary)] cursor-pointer transition focus:outline-none focus:ring-2 focus:ring-[var(--accent-soft)] ${
                      modified
                        ? "border-[var(--accent)] text-[var(--accent)]"
                        : "border-[var(--border-strong)]"
                    }`}
                  >
                    {options.map((opt) => (
                      <option key={opt.value} value={opt.value}>
                        {opt.label}
                        {opt.value === row.slot
                          ? locale === "zh"
                            ? "（默认）"
                            : " (Default)"
                          : ""}
                      </option>
                    ))}
                  </select>
                </div>
              }
            />
          );
        })}
      </SettingsGroup>

      {/* 3. One-Click Popular Cross-OS Shortcuts */}
      <div id="setting-quick-rules" className={hl("setting-quick-rules")}>
        <SettingsGroup title={t.keyboard.quickRulesTitle} subtitle={t.keyboard.quickRulesDesc}>
          {QUICK_RULES.map((def) => {
            const active = keyRules.chord_rules.some((r) => r.id === def.rule.id && r.enabled);
            return (
              <SettingsRow
                key={def.rule.id}
                title={
                  <div className="flex flex-wrap items-center gap-2">
                    <span>{locale === "zh" ? def.zhTitle : def.enTitle}</span>
                    <span className="font-mono text-[10px] font-medium px-1.5 py-0.5 rounded bg-[var(--bg-input)] text-[var(--text-secondary)]">
                      {def.dirBadge}
                    </span>
                  </div>
                }
                description={locale === "zh" ? def.zhDesc : def.enDesc}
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

      {/* 4. Mouse Wheel, Trackpad Scroll & macOS Multi-Finger Gestures */}
      <div id="setting-scroll" className={hl("setting-scroll")}>
        <SettingsGroup title={t.keyboard.scrollTitle}>
          <div className="px-4 py-3.5 space-y-3">
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-2 text-[13px] font-semibold text-[var(--text-primary)]">
                <Mouse className="w-4 h-4 text-[var(--accent)]" />
                {t.keyboard.mouseWheel}
              </div>
              <span className="text-[12px] font-mono text-[var(--text-secondary)]">
                {mouseWheel.multiplier.toFixed(1)}×
              </span>
            </div>
            <div className="flex items-center justify-between gap-4">
              <span className="text-[12px] text-[var(--text-secondary)]">
                {t.keyboard.naturalScroll}
              </span>
              <AppleSwitch
                checked={mouseWheel.invert_vertical}
                onChange={(v) =>
                  onUpdateScroll({ ...mouseWheel, invert_vertical: v }, trackpad)
                }
              />
            </div>
            <div className="flex items-center gap-3">
              <span className="text-[12px] text-[var(--text-secondary)] w-24 shrink-0">
                {t.keyboard.scrollSpeed}
              </span>
              <input
                type="range"
                min={0.5}
                max={3.0}
                step={0.1}
                value={mouseWheel.multiplier}
                onChange={(e) =>
                  onUpdateScroll(
                    { ...mouseWheel, multiplier: Number(e.target.value) },
                    trackpad
                  )
                }
                className="apple-slider flex-1"
              />
            </div>
          </div>

          <div className="px-4 py-3.5 space-y-3">
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-2 text-[13px] font-semibold text-[var(--text-primary)]">
                <Sliders className="w-4 h-4 text-[var(--accent)]" />
                {t.keyboard.trackpad}
              </div>
              <span className="text-[12px] font-mono text-[var(--text-secondary)]">
                {trackpad.multiplier.toFixed(1)}×
              </span>
            </div>
            <div className="flex items-center justify-between gap-4">
              <span className="text-[12px] text-[var(--text-secondary)]">
                {t.keyboard.naturalScroll}
              </span>
              <AppleSwitch
                checked={trackpad.invert_vertical}
                onChange={(v) =>
                  onUpdateScroll(mouseWheel, { ...trackpad, invert_vertical: v })
                }
              />
            </div>
            <div className="flex items-center gap-3">
              <span className="text-[12px] text-[var(--text-secondary)] w-24 shrink-0">
                {t.keyboard.scrollSpeed}
              </span>
              <input
                type="range"
                min={0.5}
                max={3.0}
                step={0.1}
                value={trackpad.multiplier}
                onChange={(e) =>
                  onUpdateScroll(mouseWheel, {
                    ...trackpad,
                    multiplier: Number(e.target.value),
                  })
                }
                className="apple-slider flex-1"
              />
            </div>
          </div>

          {isMac && (
            <div id="setting-gestures" className={hl("setting-gestures")}>
              <SettingsRow
                title={t.keyboard.gesturesLabel}
                description={t.keyboard.gesturesDesc}
                right={
                  <AppleSegmented<GestureMode>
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
              <div className="px-4 pb-4">
                <div className="text-[12.5px] font-semibold text-[var(--text-primary)] mb-2">
                  {t.keyboard.gestureTableTitle}
                </div>
                <div className="overflow-x-auto rounded-xl border border-[var(--border-hairline)]">
                  <table className="w-full text-left text-[12px]">
                    <thead>
                      <tr className="text-[var(--text-secondary)] bg-[var(--bg-card-subtle)]">
                        <th className="px-3 py-2 font-medium">{t.keyboard.gestureColAction}</th>
                        <th className="px-3 py-2 font-medium">{t.keyboard.gestureColResult}</th>
                        <th className="px-3 py-2 font-medium">{t.keyboard.gestureColWhen}</th>
                      </tr>
                    </thead>
                    <tbody>
                      {t.keyboard.gestureRows.map(([action, result, when]) => (
                        <tr key={action} className="border-t border-[var(--border-hairline)]">
                          <td className="px-3 py-2 text-[var(--text-primary)]">{action}</td>
                          <td className="px-3 py-2">{result}</td>
                          <td className="px-3 py-2 text-[var(--text-secondary)]">{when}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </div>
            </div>
          )}
        </SettingsGroup>
      </div>

      {/* 5. Global Shortcuts (moved here where users look for hotkeys!) */}
      <div id="setting-shortcuts" className={hl("setting-shortcuts")}>
        <SettingsGroup title={t.keyboard.shortcutsTitle} subtitle={t.keyboard.shortcutsDesc}>
          <SettingsRow
            title={t.keyboard.scSwitch}
            right={
              <select
                aria-label={t.keyboard.scSwitch}
                value={bindingId(hotkeys.switch_host)}
                onChange={(e) => {
                  const chosen = SWITCH_PRESETS.find((p) => p.id === e.target.value);
                  if (chosen) {
                    onUpdateHotkeys({ switch_host: chosen.binding });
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
            title={t.keyboard.scLock}
            right={
              <select
                aria-label={t.keyboard.scLock}
                value={bindingId(hotkeys.cursor_lock)}
                onChange={(e) => {
                  const chosen = LOCK_PRESETS.find((p) => p.id === e.target.value);
                  if (chosen) {
                    onUpdateHotkeys({ cursor_lock: chosen.binding });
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
            title={locale === "zh" ? "暂停或恢复共享" : "Pause or resume sharing"}
            right={
              <select
                aria-label={locale === "zh" ? "暂停或恢复共享" : "Pause or resume sharing"}
                value={bindingId(hotkeys.pause ?? PAUSE_PRESETS[0].binding)}
                onChange={(e) => {
                  const chosen = PAUSE_PRESETS.find((p) => bindingId(p.binding) === e.target.value);
                  if (chosen) onUpdateHotkeys({ pause: chosen.binding });
                }}
                className="font-mono text-[12px] px-2.5 py-1 rounded-md bg-[var(--bg-input)] border border-[var(--border-hairline)] text-[var(--text-primary)] cursor-pointer"
              >
                {PAUSE_PRESETS.map(({ label, binding }) => (
                  <option key={label} value={bindingId(binding)}>{label}</option>
                ))}
              </select>
            }
          />
          <SettingsRow
            title={t.keyboard.scEscape}
            right={
              <kbd className="font-mono text-[12px] px-2.5 py-1 rounded-md bg-[var(--bg-input)] border border-[var(--border-hairline)] text-[var(--text-primary)]">
                {t.keyboard.scEscapeKeys}
              </kbd>
            }
          />
        </SettingsGroup>
      </div>

      {/* 6. Collapsible Advanced Custom Keymap Studio */}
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
            <div className="text-[12px] text-[var(--text-secondary)]">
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
