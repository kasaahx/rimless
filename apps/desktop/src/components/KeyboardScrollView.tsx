import React, { useState } from "react";
import { ArrowRight, Check, ChevronDown, ChevronRight, Mouse, RotateCcw, Sliders } from "lucide-react";
import { COPY, type Locale } from "../i18n";
import type { ChordRule, KeyRuleConfig, ScrollProfile } from "../types";
import { AppleSegmented, AppleSwitch, SettingsGroup, SettingsRow } from "./AppleControls";
import { KeymapPanel } from "./KeymapPanel";

interface KeyboardScrollViewProps {
  locale: Locale;
  keyRules: KeyRuleConfig;
  mouseWheel: ScrollProfile;
  trackpad: ScrollProfile;
  onUpdateKeyRules: (next: KeyRuleConfig, toastMsg?: string) => void;
  onUpdateScroll: (mouseWheel: ScrollProfile, trackpad: ScrollProfile) => void;
}

interface QuickRuleDef {
  rule: ChordRule;
  zhTitle: string;
  zhDesc: string;
  enTitle: string;
  enDesc: string;
}

const QUICK_RULES: QuickRuleDef[] = [
  {
    zhTitle: "Mac CapsLock → Win Shift（中/英切换）",
    zhDesc: "习惯在 Mac 用大写键切换中英文时，在 Windows 上直接切换输入法中英文",
    enTitle: "Mac CapsLock → Win Shift Tap (IME)",
    enDesc: "Switch Windows CJK input mode with a single CapsLock tap",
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
    zhTitle: "Mac Ctrl+Space → Win+Space（切换输入法）",
    zhDesc: "在 Mac 键盘上按 Ctrl+Space 时切换 Windows 系统输入法",
    enTitle: "Mac Ctrl+Space → Win+Space (Input Source)",
    enDesc: "Cycle Windows keyboard layouts with macOS Ctrl+Space",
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
    zhTitle: "Mac Cmd+Q → Win Alt+F4（退出应用）",
    zhDesc: "延续 macOS 习惯，在 Windows 窗口按 ⌘Q 直接关闭程序",
    enTitle: "Mac Cmd+Q → Win Alt+F4 (Quit App)",
    enDesc: "Close Windows apps naturally with ⌘Q from macOS",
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
    zhTitle: "Mac Cmd+Space → Win Alt+Space（启动器 / 搜索）",
    zhDesc: "兼容 PowerToys Run / Flow Launcher 等桌面启动器",
    enTitle: "Mac Cmd+Space → Win Alt+Space (Launcher)",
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
    zhTitle: "Win Alt+Tab → Mac Cmd+Tab（切换应用）",
    zhDesc: "使用 Windows 键盘控制 Mac 时，按 Alt+Tab 唤起 macOS 应用切换器",
    enTitle: "Win Alt+Tab → Mac Cmd+Tab (App Switcher)",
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
  keyRules,
  mouseWheel,
  trackpad,
  onUpdateKeyRules,
  onUpdateScroll,
}) => {
  const t = COPY[locale];
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [mapDir, setMapDir] = useState<"mac_to_windows_remaps" | "windows_to_mac_remaps">(
    "mac_to_windows_remaps"
  );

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
        ? "已切换为键名直通（Ctrl→Ctrl，Option↔Alt，Cmd↔Win）"
        : "Applied Native Label Match preset"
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
        ? "已切换为物理位置对齐（Ctrl→Ctrl，Cmd↔Alt，Option↔Win）"
        : "Applied Physical Thumb Align preset"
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
    // Materialize legacy `swap_super_control_cross_os` if it was previously active so editing one
    // slot never silently resets the other slots unexpectedly.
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
      locale === "zh" ? "已更新自定义修饰键映射" : "Updated custom modifier mapping"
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

      {/* 2 Visual Modifier Preset Cards (Ctrl always maps to Ctrl; 2 presets for Option/Cmd <-> Alt/Win) */}
      <section className="space-y-2">
        <div className="flex items-center justify-between px-1">
          <h3 className="text-[13px] font-semibold text-[var(--text-primary)]">
            {t.keyboard.presetTitle}
          </h3>
          {isCustom && (
            <span className="text-[11px] font-semibold px-2 py-0.5 rounded-full bg-[var(--accent-soft)] text-[var(--accent)]">
              {t.keyboard.customBadge}
            </span>
          )}
        </div>
        <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <button
            type="button"
            onClick={applyNative}
            className={`text-left rounded-xl border p-4 transition cursor-pointer bg-[var(--bg-card)] ${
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
            <p className="text-[12px] text-[var(--text-secondary)] mt-1.5 leading-relaxed">
              {t.keyboard.presetNativeDesc}
            </p>
          </button>

          <button
            type="button"
            onClick={applyPhysical}
            className={`text-left rounded-xl border p-4 transition cursor-pointer bg-[var(--bg-card)] ${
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
            <p className="text-[12px] text-[var(--text-secondary)] mt-1.5 leading-relaxed">
              {t.keyboard.presetPhysicalDesc}
            </p>
          </button>
        </div>
      </section>

      {/* First-class Custom Modifier Combination Mapper */}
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

      {/* Quick IME & Shortcut Switches */}
      <SettingsGroup title={t.keyboard.quickRulesTitle} subtitle={t.keyboard.quickRulesDesc}>
        {QUICK_RULES.map((def) => {
          const active = keyRules.chord_rules.some((r) => r.id === def.rule.id && r.enabled);
          return (
            <SettingsRow
              key={def.rule.id}
              title={locale === "zh" ? def.zhTitle : def.enTitle}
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

      {/* Mouse Wheel & Trackpad Scrolling */}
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
            <span className="text-[12px] text-[var(--text-secondary)] w-20 shrink-0">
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
            <span className="text-[12px] text-[var(--text-secondary)] w-20 shrink-0">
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
      </SettingsGroup>

      {/* Collapsible Advanced Custom Keymap Studio */}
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
            <KeymapPanel keyRules={keyRules} onUpdate={onUpdateKeyRules} />
          </div>
        )}
      </SettingsGroup>
    </div>
  );
};
