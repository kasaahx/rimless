import React, { useState } from "react";
import { Check, ChevronDown, ChevronRight, Mouse, Sliders } from "lucide-react";
import { COPY, type Locale } from "../i18n";
import type { ChordRule, KeyRuleConfig, ScrollProfile } from "../types";
import { AppleSwitch, SettingsGroup, SettingsRow } from "./AppleControls";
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

  const isSemantic =
    keyRules.swap_super_control_cross_os &&
    Object.keys(keyRules.mac_to_windows_remaps).length === 0;
  const isPhysical =
    keyRules.mac_to_windows_remaps.SuperLeft === "AltLeft" &&
    keyRules.mac_to_windows_remaps.AltLeft === "SuperLeft";

  const applySemantic = () => {
    onUpdateKeyRules(
      {
        ...keyRules,
        mac_to_windows_remaps: {},
        windows_to_mac_remaps: {},
        swap_super_control_cross_os: true,
      },
      locale === "zh" ? "已切换为智能语义映射 (Cmd ↔ Ctrl)" : "Applied Smart Semantic preset"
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
      locale === "zh" ? "已切换为物理键位一致" : "Applied Physical Thumb preset"
    );
  };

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

      {/* 2 Visual Modifier Preset Cards */}
      <section className="space-y-2">
        <h3 className="text-[13px] font-semibold text-[var(--text-primary)] px-1">
          {t.keyboard.presetTitle}
        </h3>
        <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <button
            type="button"
            onClick={applySemantic}
            className={`text-left rounded-xl border p-4 transition cursor-pointer bg-[var(--bg-card)] ${
              isSemantic
                ? "border-[var(--accent)] ring-2 ring-[var(--accent-soft)]"
                : "border-[var(--border-hairline)] hover:border-[var(--border-strong)]"
            }`}
            style={{ boxShadow: "var(--shadow-card)" }}
          >
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-2">
                <span className="text-[14px] font-semibold text-[var(--text-primary)]">
                  {t.keyboard.presetSemanticTitle}
                </span>
                <span className="text-[10px] font-semibold px-1.5 py-0.5 rounded-full bg-[var(--accent-soft)] text-[var(--accent)]">
                  {t.keyboard.presetSemanticBadge}
                </span>
              </div>
              {isSemantic && (
                <span className="w-5 h-5 rounded-full bg-[var(--accent)] text-white flex items-center justify-center">
                  <Check className="w-3 h-3" />
                </span>
              )}
            </div>
            <p className="text-[12px] text-[var(--text-secondary)] mt-1.5 leading-relaxed">
              {t.keyboard.presetSemanticDesc}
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
